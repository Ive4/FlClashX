use super::*;
use std::io::Cursor;

#[test]
fn helper_can_pin_the_bytes_of_a_verified_image() {
    let pin = Sha256Pin::encode_reader(Cursor::new(b"abc")).unwrap();
    assert_eq!(pin, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    Sha256Pin::parse(&pin).unwrap().verify(Cursor::new(b"abc")).unwrap();
}

#[test]
fn helper_checks_user_and_binary_integrity() {
    let approved = "S-1-5-21-1-2-3-1001";
    let impostor = "S-1-5-21-1-2-3-1002";
    assert_eq!(
        check_owner(approved, impostor).unwrap_err().code,
        ErrorCode::PermissionDenied
    );
    check_owner(approved, approved).unwrap();

    let pinned =
        Sha256Pin::parse("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
            .unwrap();
    pinned.verify(Cursor::new(b"abc")).unwrap();
    assert_eq!(
        pinned.verify(Cursor::new(b"abd")).unwrap_err().code,
        ErrorCode::SignatureInvalid
    );
}
