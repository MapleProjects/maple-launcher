use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;
use std::ptr;

#[repr(C)]
struct Sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct Sqlite3Stmt {
    _private: [u8; 0],
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;

unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        pp_db: *mut *mut Sqlite3,
        flags: c_int,
        z_vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close(db: *mut Sqlite3) -> c_int;
    fn sqlite3_exec(
        db: *mut Sqlite3,
        sql: *const c_char,
        callback: Option<extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int>,
        arg: *mut c_void,
        errmsg: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        z_sql: *const c_char,
        n_byte: c_int,
        pp_stmt: *mut *mut Sqlite3Stmt,
        pz_tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut Sqlite3Stmt,
        idx: c_int,
        val: *const c_char,
        n: c_int,
        destructor: *const c_void,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_column_text(stmt: *mut Sqlite3Stmt, i_col: c_int) -> *const c_char;
    fn sqlite3_column_int(stmt: *mut Sqlite3Stmt, i_col: c_int) -> c_int;
    fn sqlite3_finalize(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_free(ptr: *mut c_void);
}

pub struct AppDb {
    db: *mut Sqlite3,
}

impl AppDb {
    pub fn open(path: &Path) -> Option<Self> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let c_path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
        let mut db: *mut Sqlite3 = ptr::null_mut();
        let rc = unsafe {
            sqlite3_open_v2(
                c_path.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                ptr::null(),
            )
        };
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                unsafe { sqlite3_close(db) };
            }
            return None;
        }
        let instance = Self { db };
        instance.exec("PRAGMA busy_timeout = 1000;");
        instance.exec("CREATE TABLE IF NOT EXISTS frequencies (id TEXT PRIMARY KEY, frequency INTEGER);");
        Some(instance)
    }

    fn exec(&self, sql: &str) {
        let Ok(c_sql) = CString::new(sql) else {
            return;
        };
        let mut errmsg: *mut c_char = ptr::null_mut();
        unsafe {
            sqlite3_exec(self.db, c_sql.as_ptr(), None, ptr::null_mut(), &mut errmsg);
            if !errmsg.is_null() {
                sqlite3_free(errmsg as *mut c_void);
            }
        }
    }

    pub fn load_frequencies(&self) -> HashMap<String, i64> {
        let mut map = HashMap::new();
        let Ok(c_sql) = CString::new("SELECT id, frequency FROM frequencies;") else {
            return map;
        };
        let mut stmt: *mut Sqlite3Stmt = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(self.db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return map;
        }
        loop {
            let step_rc = unsafe { sqlite3_step(stmt) };
            if step_rc != SQLITE_ROW {
                break;
            }
            let text_ptr = unsafe { sqlite3_column_text(stmt, 0) };
            let freq = unsafe { sqlite3_column_int(stmt, 1) } as i64;
            if !text_ptr.is_null() {
                let id = unsafe { CStr::from_ptr(text_ptr) }
                    .to_string_lossy()
                    .into_owned();
                map.insert(id, freq);
            }
        }
        unsafe { sqlite3_finalize(stmt) };
        map
    }

    pub fn increment_frequency(&self, id: &str) {
        let Ok(c_sql) = CString::new(
            "INSERT INTO frequencies (id, frequency) VALUES (?1, 1) ON CONFLICT(id) DO UPDATE SET frequency = frequency + 1;",
        ) else {
            return;
        };
        let Ok(c_id) = CString::new(id) else {
            return;
        };
        let mut stmt: *mut Sqlite3Stmt = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(self.db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return;
        }
        // SQLITE_TRANSIENT = -1
        let transient = (-1isize) as *const c_void;
        unsafe {
            sqlite3_bind_text(stmt, 1, c_id.as_ptr(), -1, transient);
            sqlite3_step(stmt);
            sqlite3_finalize(stmt);
        }
    }
}

impl Drop for AppDb {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe { sqlite3_close(self.db) };
            self.db = ptr::null_mut();
        }
    }
}
