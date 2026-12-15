// Dispatch delivery vans; costs are in cents and distances in whole km.
class Trip {
  constructor({ km, crates, stops = 1 }) {
    this.km = km;
    this.crates = crates;
    this.stops = stops;
  }
}

class Odometer {
  km = 0;

  advance(delta) {
    this.km += delta;
    return this.km;
  }
}

class CargoLog {
  crates = 0;

  record(load) {
    this.crates += load;
    return this.crates;
  }

  delivered() { return this.crates; }
}

class Van {
  #lifetime = new Odometer();
  #sinceInspection = new Odometer();
  #cargo = new CargoLog();

  constructor({ inspectionEvery = 340 } = {}) {
    this.inspectionEvery = inspectionEvery;
  }

  advance(km) {
    this.#lifetime.advance(km);
    if (this.#sinceInspection.advance(km) >= this.inspectionEvery) {
      this.#sinceInspection.advance(-this.inspectionEvery);
      return 750;
    }
    return 0;
  }

  distance() { return this.#lifetime.km; }
  inspectionDistance() { return this.#sinceInspection.km; }
  record(load) { return this.#cargo.record(load); }
  delivered() { return this.#cargo.delivered(); }
  roadCost(trip) { return trip.km * 22 + trip.crates * 3; }

  dispatch({ trip }) {
    const inspectionCost = this.advance(trip.km);
    this.record(trip.crates);
    return this.roadCost(trip) + inspectionCost;
  }
}

class HybridVan extends Van {
  roadCost(trip) { return super.roadCost(trip) - trip.stops * 18; }
}

class ChilledHybrid extends HybridVan {
  roadCost(trip) { return super.roadCost(trip) + trip.km * 5 + trip.stops * 12; }
}

const depotVan = new Van();
const fleet = [depotVan, new HybridVan({ inspectionEvery: 390 }), new ChilledHybrid(),
  new Van({ inspectionEvery: 420 }), new ChilledHybrid({ inspectionEvery: 450 }), new HybridVan()];
let cents = 0;
let digest = 0;
for (let n = 0; n < 20480; n++) {
  const slot = (5 * n + 2 * (n % 11)) % 6;
  const km = 12 + (37 * n + 9) % 72;
  const crates = 5 + (17 * n + 3) % 40;
  const trip = n % 4 === 0 ? new Trip({ km, crates }) : new Trip({ stops: 2 + n % 3, crates, km });
  const bill = fleet[slot].dispatch({ trip });
  cents += bill;
  digest = (31 * digest + bill + fleet[slot].distance()) % 1000003;
}
for (const unit of fleet) console.log(unit.distance(), unit.delivered());
console.log(cents, depotVan.inspectionDistance(), digest);
