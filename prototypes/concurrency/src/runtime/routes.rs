//! Closed-world resources for mixed wait analysis. Only the scheduler owns
//! these buffers and their pins. Neither a raw address nor a public View can
//! escape, so every possible releaser of a closing area is observable.
use super::waits::{Cause, Park, Target};
use super::*;
use crate::buffer::{Buffer, Phase};
use crate::graph::{Dependency, Mode};
use std::ops::Range;

#[derive(Clone, Debug)]
pub struct Area(Weak<Shared>, usize);
#[derive(Clone, Debug)]
pub struct Channel(Weak<Shared>, usize);
/// A clone is an alias, never an additional permit. Each transfer issues a
/// fresh id, even if the grant later returns to the same task.
#[derive(Clone, Debug)]
pub struct Grant(Weak<Shared>, u64);
#[derive(Debug)]
pub enum Message {
    Word(u64),
    Pin(Grant),
}

pub(super) struct Held {
    area: usize,
    pin: MobilePin,
}
struct Route {
    sender: TaskId,
    receiver: TaskId,
    name: &'static str,
    published: bool,
    message: Option<Message>,
}
#[derive(Default)]
pub(super) struct Routes {
    areas: Vec<(&'static str, Buffer)>,
    channels: Vec<Route>,
    next: u64,
}

impl Group {
    pub fn area(&mut self, name: &'static str, bytes: &[u8]) -> Area {
        let buffer = Buffer::new(bytes);
        let mut state = self.0.state.lock().unwrap();
        let id = state.routes.areas.len();
        state.routes.areas.push((name, buffer));
        Area(Arc::downgrade(&self.0), id)
    }

    /// One message, one designated sender and receiver. A non-blocking send
    /// cannot silently queue behind an earlier send. IDs follow spawn order.
    pub fn channel(&mut self, name: &'static str, sender: TaskId, receiver: TaskId) -> Channel {
        let mut state = self.0.state.lock().unwrap();
        let id = state.routes.channels.len();
        state.routes.channels.push(Route {
            sender,
            receiver,
            name,
            published: false,
            message: None,
        });
        Channel(Arc::downgrade(&self.0), id)
    }
}

impl Task {
    fn group_for(&self, group: &Weak<Shared>) -> Result<Arc<Shared>, Fault> {
        self.check();
        if !self.shared.ptr_eq(group) {
            return Err(Fault::WrongGroup);
        }
        Ok(self.shared.upgrade().unwrap())
    }

    pub fn acquire(
        &self,
        area: &Area,
        range: Range<usize>,
        access: Access,
    ) -> Result<Grant, Fault> {
        let shared = self.group_for(&area.0)?;
        let mut state = shared.state.lock().unwrap();
        let view = state.routes.areas[area.1]
            .1
            .view()
            .slice(range)
            .map_err(Fault::Buffer)?;
        // The mobile pin belongs to the registry. The owning slot, not this
        // internal storage key, determines who may use or return the grant.
        let pin = view
            .pin_for(&TaskKey::new(), access)
            .map_err(Fault::Buffer)?;
        let id = state.routes.next;
        state.routes.next = id.checked_add(1).ok_or(Fault::Buffer(Error::Capacity))?;
        state.slots[self.id as usize]
            .grants
            .insert(id, Held { area: area.1, pin });
        Ok(Grant(self.shared.clone(), id))
    }

    // Internal, short operations only. Do not run caller code under this lock.
    fn access<T>(
        &self,
        grant: &Grant,
        op: impl FnOnce(&MobilePin) -> Result<T, Error>,
    ) -> Result<T, Fault> {
        let shared = self.group_for(&grant.0)?;
        let state = shared.state.lock().unwrap();
        let held = state.slots[self.id as usize]
            .grants
            .get(&grant.1)
            .ok_or(Fault::Revoked)?;
        op(&held.pin).map_err(Fault::Buffer)
    }
    pub fn read(&self, grant: &Grant, offset: usize) -> Result<u8, Fault> {
        self.access(grant, |p| p.lease().get(offset))
    }
    pub fn write(&self, grant: &Grant, offset: usize, value: u8) -> Result<(), Fault> {
        self.access(grant, |p| p.lease().set(offset, value))
    }
    /// Identity check for tests, not permission to dereference a pointer.
    pub fn address(&self, grant: &Grant) -> Result<usize, Fault> {
        self.access(grant, |p| Ok(p.address() as usize))
    }
    pub fn release(&self, grant: &Grant) -> Result<(), Fault> {
        let shared = self.group_for(&grant.0)?;
        let mut state = shared.state.lock().unwrap();
        let grants = &mut state.slots[self.id as usize].grants;
        let held = grants.remove(&grant.1).ok_or(Fault::Revoked)?;
        let area = held.area;
        drop(held);
        if !grants.values().any(|h| h.area == area) {
            shared.progress(state, self.id, Some(Cause::Close(area)));
        }
        Ok(())
    }

    /// All rejection checks precede publication. On success the receiving
    /// slot immediately owns the pin, even if it never reads this message.
    pub fn send(&self, channel: &Channel, message: &Message) -> Result<(), Fault> {
        let shared = self.group_for(&channel.0)?;
        let mut state = shared.state.lock().unwrap();
        let route = &state.routes.channels[channel.1];
        if route.sender != self.id {
            return Err(Fault::WrongEndpoint);
        }
        if route.published {
            return Err(Fault::AlreadySent);
        }
        let receiver = route.receiver;
        let dest = state.endpoint(receiver)?;
        if dest.exit.is_some() || dest.stop.is_some() {
            return Err(Fault::Disconnected);
        }
        let message = match message {
            Message::Word(n) => Message::Word(*n),
            Message::Pin(grant) => {
                if !grant.0.ptr_eq(&self.shared) {
                    return Err(Fault::WrongGroup);
                }
                let source = self.id as usize;
                let held = state.slots[source]
                    .grants
                    .get(&grant.1)
                    .ok_or(Fault::Revoked)?;
                // No new dependency may be introduced after closing begins.
                if state.routes.areas[held.area].1.view().phase() != Phase::Open {
                    return Err(Fault::Buffer(Error::Closed));
                }
                let id = state.routes.next;
                state.routes.next = id.checked_add(1).ok_or(Fault::Buffer(Error::Capacity))?;
                let held = state.slots[source].grants.remove(&grant.1).unwrap();
                state.slots[receiver as usize].grants.insert(id, held);
                Message::Pin(Grant(self.shared.clone(), id))
            }
        };
        let route = &mut state.routes.channels[channel.1];
        route.message = Some(message);
        route.published = true;
        shared.progress(state, self.id, Some(Cause::Receive(channel.1)));
        Ok(())
    }

    pub async fn receive(&self, channel: &Channel, site: &'static str) -> Result<Message, Fault> {
        self.receive_until(channel, site, None).await
    }
    pub async fn receive_until(
        &self,
        channel: &Channel,
        site: &'static str,
        deadline: Option<Instant>,
    ) -> Result<Message, Fault> {
        self.group_for(&channel.0)?;
        Park::new(self, Target::Receive(channel.1), Mode::All, site, deadline).await?;
        let shared = self.group_for(&channel.0)?;
        let mut state = shared.state.lock().unwrap();
        state.routes.channels[channel.1]
            .message
            .take()
            .ok_or(Fault::Disconnected)
    }
    pub fn try_close_area(&self, area: &Area) -> Result<bool, Fault> {
        let shared = self.group_for(&area.0)?;
        let state = shared.state.lock().unwrap();
        Ok(state.routes.areas[area.1].1.try_close())
    }

    /// Start closing, then wait for existing permits. Timeout, self-wait or
    /// cycle rejection does not reopen the area or invalidate existing pins.
    pub async fn close_area(
        &self,
        area: &Area,
        site: &'static str,
        deadline: Option<Instant>,
    ) -> Result<(), Fault> {
        self.group_for(&area.0)?;
        Park::new(self, Target::Close(area.1), Mode::All, site, deadline).await
    }
}

impl State {
    pub(super) fn slot(&self, id: TaskId) -> Result<&Slot, Fault> {
        usize::try_from(id)
            .ok()
            .and_then(|i| self.slots.get(i))
            .ok_or(Fault::UnknownTask(id))
    }
    // A channel declared before run cannot name a future private IR leaf.
    // Otherwise a previously invalid endpoint could accept a pin by accident.
    fn endpoint(&self, id: TaskId) -> Result<&Slot, Fault> {
        let slot = self.slot(id)?;
        if slot.parent.is_some() {
            return Err(Fault::UnknownTask(id));
        }
        Ok(slot)
    }
    pub(super) fn channel_deps(
        &self,
        me: TaskId,
        id: usize,
    ) -> Result<Vec<Dependency<'static>>, Fault> {
        let route = &self.routes.channels[id];
        if route.receiver != me {
            return Err(Fault::WrongEndpoint);
        }
        let sender = self.endpoint(route.sender)?;
        if sender.done || route.published {
            return Ok(vec![]);
        }
        Ok(vec![Dependency::Task(route.sender, Some(route.name))])
    }
    pub(super) fn close_deps(
        &self,
        me: TaskId,
        id: usize,
    ) -> Result<Vec<Dependency<'static>>, Fault> {
        let (name, area) = &self.routes.areas[id];
        area.close();
        let mut deps = Vec::new();
        for (task, slot) in self.slots.iter().enumerate() {
            if slot.grants.values().any(|h| h.area == id) {
                if task as TaskId == me {
                    return Err(Fault::Wait(WaitError::SelfWait));
                }
                deps.push(Dependency::Task(task as TaskId, Some(name)));
            }
        }
        Ok(deps)
    }
}
