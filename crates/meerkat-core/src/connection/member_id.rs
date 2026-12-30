//! The shared encoding of member names as roster IDs.
//!
//! A host encodes a name once when seating the member. A caller that
//! already has the roster ID uses it directly.

/// Whether `name` is a valid component of a [`MemberCommsName`](super::MemberCommsName).
pub fn is_member_comms_component(name: &str) -> bool {
    super::validate_member_comms_name_component(name).is_ok()
}

/// Marker reserved for encoded member IDs. [`member_id_for_name`] encodes
/// names starting with this marker too, so every name round-trips.
pub const ENCODED_MEMBER_ID_MARKER: &str = "mk--";

/// `name` escaped: `_` as `__`, `:` as `_c`, and any other character
/// outside `[A-Za-z0-9-]` as `_x{hex}_`.
fn escape_member_name(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len() + 8);
    for c in name.chars() {
        match c {
            '_' => escaped.push_str("__"),
            ':' => escaped.push_str("_c"),
            c if c.is_ascii_alphanumeric() || c == '-' => escaped.push(c),
            c => escaped.push_str(&format!("_x{:x}_", u32::from(c))),
        }
    }
    escaped
}

/// The name an escaped body spells ([`escape_member_name`]); `None` when the
/// body is no escape production, which no encoding produced.
fn unescape_member_name(body: &str) -> Option<String> {
    let mut name = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c != '_' {
            name.push(c);
            continue;
        }
        match chars.next()? {
            '_' => name.push('_'),
            'c' => name.push(':'),
            'x' => {
                let mut hex = String::new();
                loop {
                    match chars.next()? {
                        '_' => break,
                        digit => hex.push(digit),
                    }
                }
                let code = u32::from_str_radix(&hex, 16).ok()?;
                name.push(char::from_u32(code)?);
            }
            _ => return None,
        }
    }
    Some(name)
}

/// The member ID for `name`. A valid [`MemberCommsName`](super::MemberCommsName)
/// component is its own ID unless it begins with [`ENCODED_MEMBER_ID_MARKER`].
/// All other names use the marker followed by the escaped name. The encoding
/// writes `_` as `__`, `:` as `_c` and any other character outside
/// `[A-Za-z0-9-]` as `_x{hex}_`.
/// [`name_for_member_id`] inverts it.
///
/// A host that names its identities in a form no member id can spell
/// (`team:alice`) seats each under this id, and the legacy adoption reads a
/// member's identity label through it.
pub fn member_id_for_name(name: &str) -> std::borrow::Cow<'_, str> {
    if is_member_comms_component(name) && !name.starts_with(ENCODED_MEMBER_ID_MARKER) {
        std::borrow::Cow::Borrowed(name)
    } else {
        std::borrow::Cow::Owned(format!(
            "{ENCODED_MEMBER_ID_MARKER}{}",
            escape_member_name(name)
        ))
    }
}

/// The name `member_id` encodes ([`member_id_for_name`]): the member id
/// itself when it is no encoding (it does not begin with
/// [`ENCODED_MEMBER_ID_MARKER`], or what follows the marker is no escape
/// production).
pub fn name_for_member_id(member_id: &str) -> std::borrow::Cow<'_, str> {
    match decode_member_id(member_id) {
        Some(name) => std::borrow::Cow::Owned(name),
        None => std::borrow::Cow::Borrowed(member_id),
    }
}

/// The name an encoded member id spells ([`member_id_for_name`]): `None`
/// when `member_id` does not begin with [`ENCODED_MEMBER_ID_MARKER`], or
/// what follows the marker is no escape production, which no encoding
/// produced. The one decoder of the encoding.
pub fn decode_member_id(member_id: &str) -> Option<String> {
    member_id
        .strip_prefix(ENCODED_MEMBER_ID_MARKER)
        .and_then(unescape_member_name)
}
