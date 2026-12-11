use std::mem::MaybeUninit;

use glint_core::history::Local;

fn now() -> Option<libc::tm> {
    let mut time = MaybeUninit::uninit();
    let unix = unsafe { libc::time(std::ptr::null_mut()) };
    let local = unsafe { libc::localtime_r(&unix, time.as_mut_ptr()) };
    (!local.is_null()).then(|| unsafe { time.assume_init() })
}

pub fn date_time() -> (String, String) {
    let Some(t) = now() else { return ("1970-01-01".into(), "00-00-00".into()) };
    (format!("{:04}-{:02}-{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday),
     format!("{:02}-{:02}-{:02}", t.tm_hour, t.tm_min, t.tm_sec))
}

pub fn timestamp() -> String {
    let (date, time) = date_time();
    format!("{date}_{time}")
}

pub fn local_time(unix: u64) -> Option<Local> {
    let unix = libc::time_t::try_from(unix).ok()?;
    let mut time = MaybeUninit::uninit();
    if unsafe { libc::localtime_r(&unix, time.as_mut_ptr()) }.is_null() {
        return None;
    }
    let t = unsafe { time.assume_init() };
    Some(Local { year: (t.tm_year + 1900).try_into().ok()?, month: (t.tm_mon + 1) as u16,
        day: t.tm_mday as u16, hour: t.tm_hour as u16, minute: t.tm_min as u16 })
}
