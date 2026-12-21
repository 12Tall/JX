#[repr(C)]
struct Message {
    len: u32,
    data: [u8; 252],
}
impl Message {
    fn append(&mut self, text: &[u8]) {
        for &b in text {
            if self.len >= 252 {
                break;
            }
            self.data[self.len as usize] = b;
            self.len += 1;
        }
    }
}
