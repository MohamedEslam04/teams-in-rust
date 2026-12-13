// Fixture, never compiled: `store` then `people` in one place, `people` then `store` in another.
use std::sync::Mutex;

pub struct Engine {
    store: Mutex<Store>,
    people: Mutex<People>,
}

impl Engine {
    fn names(&self) {
        let st = self.store.lock().unwrap();
        let p = self.people.lock().unwrap();
        st.fill(&p);
    }

    fn picks(&self) {
        let p = self.people.lock().unwrap();
        let st = self.store.lock().unwrap();
        p.fill(&st);
    }
}
