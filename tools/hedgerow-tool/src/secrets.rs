//! Secrets come from the environment, never from the command line (a command line is visible to
//! other programs and ends up in logs), and they are never printed.

/// The secret key from the environment variable `var`.
pub fn key_from_env(var: &str) -> Result<String, String> {
    match std::env::var(var) {
        Ok(value) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        Ok(_) => Err(format!("the secret key variable {var} is empty")),
        Err(std::env::VarError::NotPresent) => {
            Err(format!("the secret key variable {var} is not set"))
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(format!("the secret key variable {var} is not text"))
        }
    }
}

/// The password from `var`. A line break at the end (a secret that was pasted with one) is
/// dropped; the rest is the password as it is.
pub fn password_from_env(var: &str) -> Result<String, String> {
    match std::env::var(var) {
        Ok(value) => {
            let value = value.trim_end_matches(['\r', '\n']).to_string();
            if value.is_empty() {
                Err(format!("the password variable {var} is empty"))
            } else {
                Ok(value)
            }
        }
        Err(std::env::VarError::NotPresent) => {
            Err(format!("the password variable {var} is not set"))
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(format!("the password variable {var} is not text"))
        }
    }
}
