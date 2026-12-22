//! GL object name tables.

use rustc_hash::FxHashMap;

/// Names handed out by `glGen*` / `glCreate*`. A generated name without an object yet is
/// stored as `None` (GL creates the object on first bind).
pub struct Names<T> {
    next: u32,
    map: FxHashMap<u32, Option<T>>,
}

impl<T> Default for Names<T> {
    fn default() -> Self {
        Self {
            next: 1,
            map: FxHashMap::default(),
        }
    }
}

impl<T> Names<T> {
    pub fn reserve(&mut self) -> u32 {
        while self.next == 0 || self.map.contains_key(&self.next) {
            self.next = self.next.wrapping_add(1);
        }
        let n = self.next;
        self.map.insert(n, None);
        self.next = self.next.wrapping_add(1);
        n
    }

    /// `glGen*`: writes `n` fresh names.
    pub fn gen_into(&mut self, n: i32, out: *mut u32) {
        if out.is_null() || n <= 0 {
            return;
        }
        for i in 0..n as usize {
            let name = self.reserve();
            // SAFETY: the caller provides space for `n` names.
            unsafe { out.add(i).write_unaligned(name) };
        }
    }

    pub fn insert(&mut self, name: u32, value: T) {
        self.map.insert(name, Some(value));
    }

    pub fn create(&mut self, value: T) -> u32 {
        let n = self.reserve();
        self.insert(n, value);
        n
    }

    pub fn get(&self, name: u32) -> Option<&T> {
        self.map.get(&name)?.as_ref()
    }

    pub fn get_mut(&mut self, name: u32) -> Option<&mut T> {
        self.map.get_mut(&name)?.as_mut()
    }

    pub fn get_or_create(&mut self, name: u32, make: impl FnOnce() -> T) -> &mut T {
        self.map.entry(name).or_insert(None).get_or_insert_with(make)
    }

    pub fn contains(&self, name: u32) -> bool {
        self.map.get(&name).is_some_and(|o| o.is_some())
    }

    pub fn remove(&mut self, name: u32) -> Option<T> {
        self.map.remove(&name)?
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.map.values_mut().filter_map(|v| v.as_mut())
    }
}

/// Reads `n` names from a `glDelete*` argument.
///
/// # Safety
/// `names` must be null or point to `n` readable values.
pub unsafe fn read_names(n: i32, names: *const u32) -> Vec<u32> {
    if names.is_null() || n <= 0 {
        return Vec::new();
    }
    (0..n as usize).map(|i| names.add(i).read_unaligned()).collect()
}
