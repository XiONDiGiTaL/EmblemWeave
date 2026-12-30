//! Regression test for RUSTSEC-2026-0724.
//!
//! The D-Bus specification requires readers to ignore header fields with
//! codes they do not know. `zbus` 6.6.0 rejected such a message with
//! `InvalidField`, which stopped the connection from reading. The fixed
//! releases (5.19.1 and 6.9.0) skip the field and keep the message.

#![cfg(unix)]

use zbus::message::Message;

const HEADER_PREFIX: usize = 16; // fixed header (12 bytes) + fields array length (4 bytes)

fn align(fields: &mut Vec<u8>, alignment: usize) {
    while (HEADER_PREFIX + fields.len()) % alignment != 0 {
        fields.push(0);
    }
}

fn push_field(
    fields: &mut Vec<u8>,
    code: u8,
    signature: &str,
    value_alignment: usize,
    value: &[u8],
) {
    align(fields, 8);
    fields.push(code);
    fields.push(signature.len() as u8);
    fields.extend_from_slice(signature.as_bytes());
    fields.push(0);
    align(fields, value_alignment);
    fields.extend_from_slice(value);
}

fn string_value(value: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(4 + value.len() + 1);
    bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    bytes
}

fn path_field(fields: &mut Vec<u8>, path: &str) {
    push_field(fields, 1, "o", 4, &string_value(path));
}

fn member_field(fields: &mut Vec<u8>, member: &str) {
    push_field(fields, 3, "s", 4, &string_value(member));
}

fn unknown_u32_field(fields: &mut Vec<u8>, code: u8, value: u32) {
    push_field(fields, code, "u", 4, &value.to_le_bytes());
}

fn unknown_string_field(fields: &mut Vec<u8>, code: u8, value: &str) {
    push_field(fields, code, "s", 4, &string_value(value));
}

fn unknown_byte_array_field(fields: &mut Vec<u8>, code: u8, value: &[u8]) {
    let mut encoded = Vec::with_capacity(4 + value.len());
    encoded.extend_from_slice(&(value.len() as u32).to_le_bytes());
    encoded.extend_from_slice(value);
    push_field(fields, code, "ay", 4, &encoded);
}

/// Build a little-endian D-Bus method call with no body and the given fields.
fn method_call(fields: &[u8]) -> Vec<u8> {
    let mut bytes = vec![
        b'l', // little-endian
        1,    // METHOD_CALL
        0,    // flags
        1,    // protocol version
    ];
    bytes.extend_from_slice(&0u32.to_le_bytes()); // body length
    bytes.extend_from_slice(&1u32.to_le_bytes()); // serial number
    bytes.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    bytes.extend_from_slice(fields);
    // Padding between the header fields and the body.
    while bytes.len() % 8 != 0 {
        bytes.push(0);
    }
    bytes
}

fn decode(bytes: Vec<u8>) -> zbus::Result<Message> {
    let mut fds = Vec::new();
    Message::from_parts(bytes, &mut fds)
}

#[test]
fn unknown_header_fields_are_ignored() {
    let mut fields = Vec::new();
    unknown_u32_field(&mut fields, 10, 7);
    path_field(&mut fields, "/org/zbus/Test");
    unknown_byte_array_field(&mut fields, 10, &[1, 2, 3]);
    unknown_string_field(&mut fields, 0x80, "ignored");
    member_field(&mut fields, "Ping");
    unknown_u32_field(&mut fields, 0xff, 0);

    let message = decode(method_call(&fields))
        .expect("a message with unknown header fields must be accepted");
    assert_eq!(message.header().path().unwrap().as_str(), "/org/zbus/Test");
    assert_eq!(message.header().member().unwrap().as_str(), "Ping");
}

#[test]
fn malformed_unknown_header_field_is_rejected() {
    let mut fields = Vec::new();
    path_field(&mut fields, "/org/zbus/Test");
    member_field(&mut fields, "Ping");
    align(&mut fields, 8);
    // Code 10 with an empty variant signature is not a valid field value.
    fields.extend_from_slice(&[10, 0, 0, 0, 0, 0, 0, 0]);

    assert!(matches!(
        decode(method_call(&fields)),
        Err(zbus::Error::InvalidField)
    ));
}

#[test]
fn repeated_known_header_field_is_rejected() {
    let mut fields = Vec::new();
    path_field(&mut fields, "/org/zbus/Test");
    path_field(&mut fields, "/org/zbus/Other");
    member_field(&mut fields, "Ping");

    let result = decode(method_call(&fields));
    assert!(
        matches!(result, Err(zbus::Error::InvalidField)),
        "unexpected result: {:?}",
        result.map(|_| ())
    );
}
