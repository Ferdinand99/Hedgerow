use hedgerow_backend::{OpError, OpErrorKind};
use hedgerow_ui_model::{message_for, Locale};

fn err(kind: OpErrorKind) -> OpError {
    OpError::new(kind, "a technical detail that is never the message")
}

#[test]
fn every_error_kind_has_a_message_in_both_languages() {
    for kind in OpErrorKind::ALL {
        for locale in [Locale::En, Locale::Nb] {
            let text = message_for(&err(kind), "X", locale);
            assert!(!text.starts_with("error."), "{kind:?} {locale:?}: {text}");
            assert!(!text.contains('{'), "{kind:?} {locale:?}: {text}");
            assert!(!text.contains("technical detail"), "{kind:?}: {text}");
            assert!(!text.is_empty());
        }
    }
}

#[test]
fn the_name_of_the_app_is_in_the_message_that_is_about_it() {
    for kind in [
        OpErrorKind::SignatureInvalid,
        OpErrorKind::AppRunning,
        OpErrorKind::NameTaken,
        OpErrorKind::Cancelled,
        OpErrorKind::Busy,
    ] {
        assert!(
            message_for(&err(kind), "Nimble Newt", Locale::En).contains("Nimble Newt"),
            "{kind:?}"
        );
    }
}

#[test]
fn a_signature_failure_says_signature() {
    let text = message_for(
        &err(OpErrorKind::SignatureInvalid),
        "Nimble Newt",
        Locale::En,
    );
    assert!(text.contains("signature"), "{text}");
    let text = message_for(
        &err(OpErrorKind::SignatureInvalid),
        "Nimble Newt",
        Locale::Nb,
    );
    assert!(text.contains("signaturen"), "{text}");
}

#[test]
fn a_failure_that_is_not_about_an_app_reads_without_a_name() {
    let text = message_for(&err(OpErrorKind::Other), "", Locale::En);
    assert!(
        text.starts_with("Something went wrong with the app"),
        "{text}"
    );
    let text = message_for(&err(OpErrorKind::Other), "", Locale::Nb);
    assert!(text.starts_with("Noe gikk galt med appen"), "{text}");
}

#[test]
fn the_new_kinds_have_their_own_texts() {
    let en = |k| message_for(&err(k), "X", Locale::En);
    assert!(en(OpErrorKind::RateLimited).contains("GitHub"));
    assert!(en(OpErrorKind::Cancelled).contains("cancelled"));
    assert!(en(OpErrorKind::NameTaken).contains("Another program"));
}
