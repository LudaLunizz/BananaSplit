//! One mixer per client name in a Windows session: a named mutex, held until
//! the process ends. Starting a second one while the first was still coming up
//! (the port is noted late, after the audio is open) used to start a second
//! audio engine on the same devices.

use super::ffi::{CreateMutexW, GetLastError, wide};

const ERROR_ALREADY_EXISTS: u32 = 183;

/// The kernel object's name: `Local\` (this session only; another user's
/// BananaSplit is another one), no backslash in the client name.
pub fn mutex_name(client: &str) -> String {
    format!("Local\\BananaSplit-{}", client.replace('\\', "_"))
}

/// Am I the first with this client name? The mutex is kept for the life of
/// the process (Windows closes it with the process). `true` when the claim is
/// mine, and also when it could not be made at all (then nothing stops it).
pub fn claim(client: &str) -> bool {
    let name = wide(&mutex_name(client));
    // SAFETY: a NUL-terminated name; the handle is deliberately never closed.
    unsafe {
        let h = CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr());
        if h.is_null() {
            return true;
        }
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_claim_of_a_name_is_refused() {
        let me = format!("test-{}", std::process::id());
        assert!(claim(&me), "the first is mine");
        assert!(!claim(&me), "the second is not, while the process lives");
        assert!(claim(&format!("{me}-other")), "another client name is another claim");
    }

    #[test]
    fn the_name_is_one_kernel_object_name() {
        assert_eq!(mutex_name("BananaSplit"), "Local\\BananaSplit-BananaSplit");
        assert_eq!(mutex_name("a\\b"), "Local\\BananaSplit-a_b", "no backslash in it");
    }
}
