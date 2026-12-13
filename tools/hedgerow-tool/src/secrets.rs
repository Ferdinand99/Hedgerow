//! Secrets come from the environment (or, for a key, from a file the caller names), never from
//! the command line (a command line is visible to other programs and ends up in logs), and they
//! are never printed. They are held in [`Zeroizing`] strings, which are wiped when dropped. That
//! covers this tool's own copies; the signing library makes copies of its own that it does not
//! wipe, which is accepted for a short-lived command line program.
//!
//! The name of an environment variable is checked before it is used, and a name that is not a
//! plain variable name is refused without being shown: someone who passes the secret itself where
//! the name belongs (`--key-env "$SECRET"`) must not see it echoed in an error message.

use zeroize::Zeroizing;

/// The longest name of an environment variable that is accepted.
const MAX_NAME: usize = 64;

/// Whether `name` is a plain environment variable name: `^[A-Z_][A-Z0-9_]{0,63}$`.
pub fn is_env_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_NAME
        && (bytes[0].is_ascii_uppercase() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

/// `name` if it is a variable name, else an error that does not show it.
pub fn checked_env_name(name: &str) -> Result<&str, String> {
    if is_env_name(name) {
        Ok(name)
    } else {
        Err(
            "the name of an environment variable (A-Z, 0-9 and _, at most 64 characters) is \
             needed here; the value given is not one and is not shown"
                .into(),
        )
    }
}

/// The secret key from the environment variable `var`.
pub fn key_from_env(var: &str) -> Result<Zeroizing<String>, String> {
    let var = checked_env_name(var)?;
    match std::env::var(var) {
        Ok(value) => {
            let value = Zeroizing::new(value);
            let trimmed = value.trim();
            if trimmed.is_empty() {
                Err(format!("the secret key variable {var} is empty"))
            } else {
                Ok(Zeroizing::new(trimmed.to_string()))
            }
        }
        Err(std::env::VarError::NotPresent) => {
            Err(format!("the secret key variable {var} is not set"))
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(format!("the secret key variable {var} is not text"))
        }
    }
}

/// The secret key from a file (the `.key` file of `keygen`).
pub fn key_from_file(path: &std::path::Path) -> Result<Zeroizing<String>, String> {
    let text = Zeroizing::new(
        std::fs::read_to_string(path)
            .map_err(|e| format!("the key file {}: {e}", path.display()))?,
    );
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(format!("the key file {} is empty", path.display()));
    }
    Ok(Zeroizing::new(trimmed.to_string()))
}

/// The password from `var`. A line break at the end (a secret that was pasted with one) is
/// dropped; the rest is the password as it is.
pub fn password_from_env(var: &str) -> Result<Zeroizing<String>, String> {
    let var = checked_env_name(var)?;
    match std::env::var(var) {
        Ok(value) => {
            let value = Zeroizing::new(value);
            let trimmed = value.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                Err(format!("the password variable {var} is empty"))
            } else {
                Ok(Zeroizing::new(trimmed.to_string()))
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

/// Asks for a password on the terminal, without showing it. `confirm` asks twice.
pub fn ask_password(prompt: &str, confirm: bool) -> Result<Zeroizing<String>, String> {
    let read = |text: &str| {
        rpassword::prompt_password(text)
            .map(Zeroizing::new)
            .map_err(|e| format!("could not read a password (use a password variable): {e}"))
    };
    let first = read(prompt)?;
    if confirm {
        let second = read("Again: ")?;
        if *first != *second {
            return Err("the two passwords differ".into());
        }
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_variable_names_are_accepted() {
        for name in ["A", "_", "CATALOG_SIGNING_KEY", "HEDGEROW_UPDATE_KEY_2"] {
            assert!(is_env_name(name), "{name}");
        }
        assert!(is_env_name(&"A".repeat(64)));
    }

    #[test]
    fn anything_else_is_refused_without_being_shown() {
        for name in [
            "",
            "lower",
            "1ABC",
            "A-B",
            "A B",
            "dW50cnVzdGVkIGNvbW1lbnQ6IA==",
            "A=B",
            &"A".repeat(65),
        ] {
            assert!(!is_env_name(name), "{name}");
            let err = checked_env_name(name).unwrap_err();
            if !name.is_empty() {
                assert!(!err.contains(name), "{err}");
            }
        }
    }
}
