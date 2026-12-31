//! Read local wall time without connecting to a provider, device or network.
use crate::i18n::Locale;

#[cfg(windows)]
fn hour() -> u8 {
    use windows::Win32::Foundation::SYSTEMTIME;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SYSTEMTIME);
    }
    let mut time = SYSTEMTIME::default();
    // SAFETY: output points to a writable, initialized Windows SYSTEMTIME.
    unsafe {
        GetLocalTime(&mut time);
    }
    time.wHour as u8
}

#[cfg(target_os = "macos")]
fn hour() -> u8 {
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: time(NULL) needs no output storage, and localtime_r initializes
    // the output buffer before returning a non-null pointer.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        if now == -1 || libc::localtime_r(&now, local.as_mut_ptr()).is_null() {
            return 0;
        }
        local.assume_init().tm_hour as u8
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn hour() -> u8 {
    0
}

fn phrase(locale: Locale, hour: u8) -> &'static str {
    match (locale, hour) {
        (Locale::ZhCn, 5..=10) => "早上好，我是 Domo",
        (Locale::ZhCn, 11..=12) => "中午好，我是 Domo",
        (Locale::ZhCn, 13..=17) => "下午好，我是 Domo",
        (Locale::ZhCn, 18..=23) => "晚上好，我是 Domo",
        (Locale::ZhCn, _) => "你好，我是 Domo",
        (Locale::EnUs, 5..=11) => "Good morning, I’m Domo",
        (Locale::EnUs, 12..=17) => "Good afternoon, I’m Domo",
        (Locale::EnUs, 18..=23) => "Good evening, I’m Domo",
        (Locale::EnUs, _) => "Hello, I’m Domo",
    }
}

pub(in crate::gpui_app) fn greeting(locale: Locale) -> &'static str {
    phrase(locale, hour())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_greeting_handles_midnight_noon_and_evening() {
        use Locale::*;
        assert_eq!(phrase(ZhCn, 0), "你好，我是 Domo");
        assert!(phrase(ZhCn, 5).starts_with("早上好"));
        assert!(phrase(ZhCn, 11).starts_with("中午好"));
        assert!(phrase(ZhCn, 13).starts_with("下午好"));
        assert!(phrase(ZhCn, 18).starts_with("晚上好"));
        assert!(phrase(EnUs, 11).starts_with("Good morning"));
        assert!(phrase(EnUs, 12).starts_with("Good afternoon"));
        assert!(phrase(EnUs, 23).starts_with("Good evening"));
        assert!(hour() < 24);
        assert!(greeting(ZhCn).ends_with("Domo"));
    }
}
