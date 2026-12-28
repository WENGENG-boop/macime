//! Minimal bindings to rime.dll (librime 1.19). Field order follows rime_api.h.
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;

pub type SessionId = usize;
type Unused = *const c_void;

#[repr(C)]
struct Traits {
    data_size: c_int,
    shared_data_dir: *const c_char,
    user_data_dir: *const c_char,
    distribution_name: *const c_char,
    distribution_code_name: *const c_char,
    distribution_version: *const c_char,
    app_name: *const c_char,
    modules: *const *const c_char,
    min_log_level: c_int,
    log_dir: *const c_char,
    prebuilt_data_dir: *const c_char,
    staging_dir: *const c_char,
}

#[repr(C)]
struct Composition {
    length: c_int,
    cursor_pos: c_int,
    sel_start: c_int,
    sel_end: c_int,
    preedit: *mut c_char,
}

#[repr(C)]
struct RawCandidate {
    text: *mut c_char,
    comment: *mut c_char,
    reserved: *mut c_void,
}

#[repr(C)]
struct Menu {
    page_size: c_int,
    page_no: c_int,
    is_last_page: c_int,
    highlighted: c_int,
    num_candidates: c_int,
    candidates: *mut RawCandidate,
    select_keys: *mut c_char,
}

#[repr(C)]
struct Context {
    data_size: c_int,
    composition: Composition,
    menu: Menu,
    commit_text_preview: *mut c_char,
    select_labels: *mut *mut c_char,
}

#[repr(C)]
struct Commit {
    data_size: c_int,
    text: *mut c_char,
}

#[repr(C)]
struct CandIter {
    ptr: *mut c_void,
    index: c_int,
    candidate: RawCandidate,
}

type SessBool = unsafe extern "C" fn(SessionId) -> c_int;
type SessVoid = unsafe extern "C" fn(SessionId);

#[repr(C)]
struct Api {
    data_size: c_int,
    setup: unsafe extern "C" fn(*mut Traits),
    set_notification_handler: Unused,
    initialize: unsafe extern "C" fn(*mut Traits),
    finalize: unsafe extern "C" fn(),
    _maintenance: [Unused; 3],
    deployer_initialize: unsafe extern "C" fn(*mut Traits),
    prebuild: Unused,
    deploy: unsafe extern "C" fn() -> c_int,
    _deploy_more: [Unused; 3],
    create_session: unsafe extern "C" fn() -> SessionId,
    find_session: Unused,
    destroy_session: SessBool,
    _cleanup: [Unused; 2],
    process_key: unsafe extern "C" fn(SessionId, c_int, c_int) -> c_int,
    commit_composition: SessBool,
    clear_composition: SessVoid,
    get_commit: unsafe extern "C" fn(SessionId, *mut Commit) -> c_int,
    free_commit: unsafe extern "C" fn(*mut Commit) -> c_int,
    get_context: unsafe extern "C" fn(SessionId, *mut Context) -> c_int,
    free_context: unsafe extern "C" fn(*mut Context) -> c_int,
    _status: [Unused; 2],
    set_option: unsafe extern "C" fn(SessionId, *const c_char, c_int),
    // get_option .. get_current_schema
    _options: [Unused; 6],
    select_schema: unsafe extern "C" fn(SessionId, *const c_char) -> c_int,
    // schema_open .. config_end
    _config: [Unused; 12],
    // simulate_key_sequence, register_module, find_module, run_task,
    // get_{shared,user}_data_dir, get_sync_dir, get_user_id, get_user_data_sync_dir
    _misc: [Unused; 9],
    // config_init .. config_begin_list
    _config2: [Unused; 13],
    get_input: unsafe extern "C" fn(SessionId) -> *const c_char,
    get_caret_pos: Unused,
    select_candidate: unsafe extern "C" fn(SessionId, usize) -> c_int,
    get_version: unsafe extern "C" fn() -> *const c_char,
    set_caret_pos: Unused,
    select_candidate_on_current_page: Unused,
    candidate_list_begin: unsafe extern "C" fn(SessionId, *mut CandIter) -> c_int,
    candidate_list_next: unsafe extern "C" fn(*mut CandIter) -> c_int,
    candidate_list_end: unsafe extern "C" fn(*mut CandIter),
    // user_config_open, candidate_list_from_index, get_prebuilt_data_dir, get_staging_dir,
    // commit_proto, context_proto, status_proto, get_state_label, delete_candidate,
    // delete_candidate_on_current_page, get_state_label_abbreviated
    _later: [Unused; 11],
    set_input: unsafe extern "C" fn(SessionId, *const c_char) -> c_int,
    // get_{shared_data,user_data,prebuilt_data,staging,sync}_dir_s
    _dirs: [Unused; 5],
    highlight_candidate: unsafe extern "C" fn(SessionId, usize) -> c_int,
}

pub struct Rime {
    api: *const Api,
    _lib: libloading::Library,
}

unsafe fn text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

fn cpath(p: &Path) -> CString {
    CString::new(p.to_string_lossy().as_bytes()).unwrap()
}

unsafe fn open(dll: &Path) -> Result<(libloading::Library, *const Api), String> {
    let lib = libloading::Library::new(dll).map_err(|e| format!("{}: {e}", dll.display()))?;
    let get: libloading::Symbol<unsafe extern "C" fn() -> *const Api> =
        lib.get(b"rime_get_api\0").map_err(|e| e.to_string())?;
    let api = get();
    Ok((lib, api))
}

/// Shared, user and build directories. The CStrings must outlive the returned Traits.
unsafe fn traits(dirs: &(CString, CString, CString)) -> Traits {
    let mut t: Traits = std::mem::zeroed();
    t.data_size = (std::mem::size_of::<Traits>() - std::mem::size_of::<c_int>()) as c_int;
    t.shared_data_dir = dirs.0.as_ptr();
    t.user_data_dir = dirs.1.as_ptr();
    t.staging_dir = dirs.2.as_ptr();
    t.distribution_name = c"macime".as_ptr();
    t.distribution_code_name = c"macime".as_ptr();
    t.distribution_version = c"0.1".as_ptr();
    t.app_name = c"rime.macime".as_ptr();
    // Privacy: errors only, stderr only. Nothing typed is ever written to a log file.
    t.min_log_level = 2;
    t.log_dir = c"".as_ptr();
    t
}

impl Rime {    pub fn load(dll: &Path, shared: &Path, user: &Path, build: &Path) -> Result<Rime, String> {
        unsafe {
            let (lib, api) = open(dll)?;
            let dirs = (cpath(shared), cpath(user), cpath(build));
            let mut t = traits(&dirs);
            ((*api).setup)(&mut t);
            ((*api).initialize)(&mut t);
            Ok(Rime { api, _lib: lib })
        }
    }

    /// Compile schemas and dictionaries into `build`, as `rime_deployer --build` does. Done in
    /// process because rime_deployer.exe reads its arguments in the ANSI code page and crashes
    /// on paths with Chinese in them.
    pub fn deploy(dll: &Path, shared: &Path, user: &Path, build: &Path) -> Result<(), String> {
        unsafe {
            let (_lib, api) = open(dll)?;
            let dirs = (cpath(shared), cpath(user), cpath(build));
            let mut t = traits(&dirs);
            ((*api).setup)(&mut t);
            ((*api).deployer_initialize)(&mut t);
            let ok = ((*api).deploy)() != 0;
            ((*api).finalize)();
            if ok {
                Ok(())
            } else {
                Err("deploy failed".into())
            }
        }
    }

    pub fn version(&self) -> String {
        unsafe { text(((*self.api).get_version)()) }
    }

    pub fn session(&self, schema: &str) -> Result<SessionId, String> {
        unsafe {
            let s = ((*self.api).create_session)();
            let id = CString::new(schema).unwrap();
            if s == 0 || ((*self.api).select_schema)(s, id.as_ptr()) == 0 {
                return Err(format!("cannot open schema {schema}"));
            }
            Ok(s)
        }
    }

    pub fn key(&self, s: SessionId, keycode: i32) -> bool {
        unsafe { ((*self.api).process_key)(s, keycode, 0) != 0 }
    }

    pub fn set_option(&self, s: SessionId, name: &str, on: bool) {
        let n = CString::new(name).unwrap();
        unsafe { ((*self.api).set_option)(s, n.as_ptr(), on as c_int) }
    }

    pub fn clear(&self, s: SessionId) {
        unsafe { ((*self.api).clear_composition)(s) }
    }

    pub fn commit_composition(&self, s: SessionId) {
        unsafe {
            ((*self.api).commit_composition)(s);
        }
    }

    pub fn take_commit(&self, s: SessionId) -> Option<String> {
        unsafe {
            let mut c = Commit { data_size: 0, text: std::ptr::null_mut() };
            c.data_size = (std::mem::size_of::<Commit>() - std::mem::size_of::<c_int>()) as c_int;
            if ((*self.api).get_commit)(s, &mut c) == 0 {
                return None;
            }
            let r = text(c.text);
            ((*self.api).free_commit)(&mut c);
            Some(r)
        }
    }

    /// Replace the whole input at once: one conversion instead of one per letter. Falls back to
    /// typing the letters when this rime.dll predates set_input.
    pub fn set_input(&self, s: SessionId, input: &str) {
        unsafe {
            // data_size counts the bytes after the data_size field itself.
            let have = (*self.api).data_size as usize + std::mem::size_of::<c_int>();
            let need = std::mem::offset_of!(Api, set_input) + std::mem::size_of::<usize>();
            if have >= need {
                let c = CString::new(input).unwrap_or_default();
                ((*self.api).set_input)(s, c.as_ptr());
                return;
            }
        }
        self.clear(s);
        for b in input.bytes() {
            self.key(s, b as i32);
        }
    }

    pub fn input(&self, s: SessionId) -> String {
        unsafe { text(((*self.api).get_input)(s)) }
    }

    /// Preedit text and cursor position (byte offset).
    pub fn preedit(&self, s: SessionId) -> (String, usize) {
        unsafe {
            let mut c: Context = std::mem::zeroed();
            c.data_size = (std::mem::size_of::<Context>() - std::mem::size_of::<c_int>()) as c_int;
            if ((*self.api).get_context)(s, &mut c) == 0 {
                return (String::new(), 0);
            }
            let r = (text(c.composition.preedit), c.composition.cursor_pos.max(0) as usize);
            ((*self.api).free_context)(&mut c);
            r
        }
    }

    /// How many of the first `n` candidates read all of the letters. rime lists those that read
    /// more first, so "taiduan" has 太短 and then 态度, which leaves "an" for later.
    pub fn whole(&self, s: SessionId, n: usize) -> usize {
        let reads_all = |i: usize| unsafe {
            // data_size counts the bytes after the data_size field itself.
            let have = (*self.api).data_size as usize + std::mem::size_of::<c_int>();
            if have >= std::mem::size_of::<Api>() {
                ((*self.api).highlight_candidate)(s, i);
            }
            let mut c: Context = std::mem::zeroed();
            c.data_size = (std::mem::size_of::<Context>() - std::mem::size_of::<c_int>()) as c_int;
            if ((*self.api).get_context)(s, &mut c) == 0 {
                return false;
            }
            // What is highlighted ends here in the preedit; letters not read follow.
            let all = c.composition.sel_end.max(0) as usize == text(c.composition.preedit).len();
            ((*self.api).free_context)(&mut c);
            all
        };
        if n == 0 {
            return 0;
        }
        if reads_all(n - 1) {
            reads_all(0);
            return n;
        }
        // The first that does not is in low..=high.
        let (mut low, mut high) = (0, n - 1);
        while low < high {
            let mid = (low + high) / 2;
            if reads_all(mid) {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        reads_all(0);
        low
    }

    pub fn candidates(&self, s: SessionId, max: usize) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let mut it: CandIter = std::mem::zeroed();
            if ((*self.api).candidate_list_begin)(s, &mut it) == 0 {
                return out;
            }
            while out.len() < max && ((*self.api).candidate_list_next)(&mut it) != 0 {
                out.push(text(it.candidate.text));
            }
            ((*self.api).candidate_list_end)(&mut it);
        }
        out
    }

    /// Select by index in the whole candidate list.
    pub fn select(&self, s: SessionId, index: usize) -> bool {
        unsafe { ((*self.api).select_candidate)(s, index) != 0 }
    }

    pub fn destroy(&self, s: SessionId) {
        unsafe {
            ((*self.api).destroy_session)(s);
        }
    }
}

impl Drop for Rime {
    fn drop(&mut self) {
        unsafe { ((*self.api).finalize)() }
    }
}
