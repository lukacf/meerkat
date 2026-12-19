//! Optional form hints from a closed, authenticated listing. Project only
//! the parts an operator can fill in. This does not validate any arguments.

use serde_json::{Value, json};
use std::collections::BTreeSet;

// Keep the public argument grammar in fixed_http_read::PublicReadArguments.
// Never suggest filling a credential in a form whose values reach a model.
fn public_name(name: &str) -> bool {
    if name.len() > 64
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return false;
    }
    let normalized = name.replace(['-', '_'], "").to_ascii_lowercase();
    !matches!(
        normalized.as_str(),
        "auth" | "key" | "pin" | "otp" | "pwd" | "session"
    ) && ![
        "password",
        "passwd",
        "passphrase",
        "passcode",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "signingkey",
        "authkey",
        "authcode",
        "authentication",
        "authorization",
        "oauth",
        "authheader",
        "credential",
        "bearer",
        "cookie",
        "sessionid",
        "sessionkey",
        "jwt",
    ]
    .into_iter()
    .any(|word| normalized.contains(word))
}

// Reject unknown keywords at both levels. In particular a conditional,
// reference or dynamic property may change what inputs are required.
fn annotation(key: &str) -> bool {
    matches!(
        key,
        "title" | "description" | "$comment" | "examples" | "default" | "deprecated"
    )
}

pub(super) fn fields(schema: &Value) -> Option<Vec<Value>> {
    let root = schema.as_object()?;
    if root.get("type")? != "object"
        || !root.iter().all(|(key, value)| match key.as_str() {
            "type" | "properties" | "required" | "$schema" => true,
            "additionalProperties" => value.is_boolean(),
            other => annotation(other),
        })
    {
        return None;
    }
    let properties = root.get("properties")?.as_object()?;
    if !(1..=16).contains(&properties.len()) {
        return None;
    }
    let mut required = BTreeSet::new();
    if let Some(value) = root.get("required") {
        for item in value.as_array()? {
            let name = item.as_str()?;
            if !properties.contains_key(name) || !required.insert(name) {
                return None;
            }
        }
    }

    let mut fields = Vec::with_capacity(properties.len());
    for (name, property) in properties {
        let field = property.as_object()?;
        let kind = field.get("type")?.as_str()?;
        if !public_name(name)
            || !matches!(kind, "string" | "integer" | "boolean")
            || !field.keys().all(|key| {
                annotation(key)
                    || matches!(
                        key.as_str(),
                        "type"
                            | "enum"
                            | "const"
                            | "minLength"
                            | "maxLength"
                            | "pattern"
                            | "minimum"
                            | "maximum"
                            | "exclusiveMinimum"
                            | "exclusiveMaximum"
                            | "multipleOf"
                    )
            })
        {
            return None;
        }
        fields.push(json!({"name":name, "type":kind, "required":required.contains(name.as_str())}));
    }
    Some(fields)
}
