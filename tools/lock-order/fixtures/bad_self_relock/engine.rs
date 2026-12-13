// Fixture, never compiled: the 0.2.9 deadlock class. `members_known` takes `store`, and
// `add_pick` calls it while its own `store` guard is alive: a std Mutex is not re-entrant.
use std::sync::Mutex;

pub struct Engine {
    store: Mutex<Store>,
    people: Mutex<People>,
}

impl Engine {
    fn members_known(&self, conv: &str) -> bool {
        self.store.lock().unwrap().has_members(conv)
    }

    fn add_pick(&self, conv: &str) {
        let st = self.store.lock().unwrap();
        if self.members_known(conv) {
            st.touch(conv);
        }
    }
}
