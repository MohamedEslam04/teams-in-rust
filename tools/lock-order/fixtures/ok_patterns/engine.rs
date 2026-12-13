// Fixture, never compiled: code that takes locks one after another or in one order and is
// fine. The scanner must report nothing here.
use std::sync::Mutex;

pub struct Engine {
    store: Mutex<Store>,
    people: Mutex<People>,
    view: Mutex<View>,
}

impl Engine {
    fn read_store(&self) -> u32 {
        self.store.lock().unwrap().count()
    }

    // The guard is dropped before the second lock.
    fn dropped_first(&self) {
        let st = self.store.lock().unwrap();
        let n = st.count();
        drop(st);
        self.people.lock().unwrap().set(n);
        self.read_store();
    }

    // Match arms: each arm's temporary ends with the arm.
    fn arms(&self, r: Result<u32, ()>) {
        match r {
            Ok(h) => self.people.lock().unwrap().home = Some(h),
            Err(_) => {
                self.read_store();
                return;
            }
        }
    }

    // A temporary in `if let` / `else if let` lives for its block only.
    fn if_let(&self, id: u32, added: bool) {
        if added && let Some(m) = self.people.lock().unwrap().members.get_mut(&id) {
            m.clear();
        } else if let Some(v) = self.view.lock().unwrap().rows.first() {
            let _ = v;
        }
        self.read_store();
        self.people.lock().unwrap().touch();
    }

    // A temporary in a plain `if` condition is dropped before the block.
    fn cond(&self) {
        if self.people.lock().unwrap().is_empty() {
            self.read_store();
        }
    }

    // One order only: `store` then `view`.
    fn ordered(&self) {
        let st = self.store.lock().unwrap();
        self.view.lock().unwrap().rows.push(st.count());
    }
}
