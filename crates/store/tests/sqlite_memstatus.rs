//! SQLite keeps no count of the memory it allocates (#546). With the count on, as SQLite builds by default, every
//! allocation and free in every connection takes one process-wide mutex around the C allocator, so readers on many
//! threads queue on it. A test binary of its own, as the setting is process-wide and only takes before SQLite starts.

use stage_select_store::Store;

#[test]
fn sqlite_counts_none_of_the_memory_it_allocates() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.settings().unwrap();
    // Counted, SQLite would hold some memory now: the connections' page caches and schemas.
    assert_eq!(unsafe { rusqlite::ffi::sqlite3_memory_used() }, 0);
}
