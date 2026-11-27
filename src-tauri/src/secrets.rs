//! Account passwords live only in Windows Credential Manager, never in
//! settings.json or logs. Each entry is keyed by service "otp-tray" and
//! user "otp-tray:<account_id>".

const SERVICE: &str = "otp-tray";

fn entry(account_id: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, &format!("otp-tray:{account_id}"))
}

pub fn set_password(account_id: &str, pw: &str) -> keyring::Result<()> {
    entry(account_id)?.set_password(pw)
}

pub fn get_password(account_id: &str) -> keyring::Result<String> {
    entry(account_id)?.get_password()
}

pub fn delete_password(account_id: &str) -> keyring::Result<()> {
    entry(account_id)?.delete_credential()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "uses the real Windows Credential Manager; set OTP_TRAY_KEYRING_TESTS=1 and run with --ignored"]
    fn keyring_roundtrip() {
        if std::env::var("OTP_TRAY_KEYRING_TESTS").as_deref() != Ok("1") {
            return;
        }
        let id = "test-keyring-roundtrip";
        set_password(id, "s3cret-test-value").unwrap();
        assert_eq!(get_password(id).unwrap(), "s3cret-test-value");
        delete_password(id).unwrap();
        assert!(get_password(id).is_err());
    }
}
