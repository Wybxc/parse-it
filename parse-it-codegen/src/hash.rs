use hashlink::LinkedHashMap;
pub use rustc_hash::{FxBuildHasher as Hasher, FxHashMap as HashMap, FxHashSet as HashSet};
pub type OrderedMap<K, V> = LinkedHashMap<K, V, Hasher>;
