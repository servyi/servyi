//! Reading the arguments a call was given: strings, numbers, paths
//! (null bytes refused at the door), the content of a write, the
//! encoding of a read, the options' flags.

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};
use base64::engine::DecodePaddingMode;
use base64::Engine as _;
use vm::{Args, Handle, HandleScope, Heap, Object, Tagged, ThreadState, Value, VM};

use super::errors::{invalid_encoding, not_a_path, not_data, null_byte_path, FsError};
use super::objects::name_handle;
use super::*;

/// The data of a write, as the script gave it: a string, or an array
/// of numbers.
pub(super) enum Content {
    Text(String),
    Bytes(Vec<u8>),
}

/// Read argument `index` of a call, when it is a string.
pub(super) fn text(heap: &mut Heap, args: &Args, index: usize) -> Option<String> {
    vm::StringRef::try_from(heap, args.get_handle(heap, index).as_tagged(heap))
        .map(|string| string.to_rust_string(heap))
}

/// Read argument `index` of a call, when it is a whole number.
pub(super) fn number(heap: &mut Heap, args: &Args, index: usize) -> Option<i64> {
    args.get_handle(heap, index).as_tagged(heap).to_i64()
}

/// The path argument of a call, as the script named it. A null byte
/// in it never reaches the kernel: it is refused at the door, as Node
/// refuses it.
pub(super) fn path_argument(heap: &mut Heap, args: &Args) -> Result<String, FsError> {
    let path = text(heap, args, 0).ok_or_else(|| not_a_path(ARGUMENT_PATH))?;
    check_no_null(&path, ARGUMENT_PATH)?;
    Ok(path)
}

/// The byte no path may carry.
const NULL_BYTE: char = '\0';

/// A path-shaped argument's null-byte check.
pub(super) fn check_no_null(path: &str, what: &str) -> Result<(), FsError> {
    if path.contains(NULL_BYTE) {
        return Err(null_byte_path(what, path));
    }
    Ok(())
}

/// The second path of a call that takes two, as the script named it.
pub(super) fn dest_argument(
    heap: &mut Heap,
    args: &Args,
    index: usize,
    what: &str,
) -> Result<String, FsError> {
    let path = text(heap, args, index).ok_or_else(|| not_a_path(what))?;
    check_no_null(&path, what)?;
    Ok(path)
}

/// The content argument of a write: a string, or an array of numbers.
pub(super) fn content(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<Content, FsError> {
    if let Some(text) = text(heap, args, index) {
        return Ok(Content::Text(text));
    }
    // an array of numbers
    state
        .handle_scope(|scope| {
            let value = args.get_handle(heap, index).as_tagged(heap);
            let array = scope.cast::<Object>(heap, value)?;
            let length = array_length(vm, heap, state, &scope, array)?;
            let mut bytes = Vec::new();
            for i in 0..length {
                let byte = array_element(vm, heap, state, &scope, array, i)?.to_i64()?;
                if !BYTE_RANGE.contains(&byte) {
                    return None;
                }
                bytes.push(byte as u8);
            }
            Some(Content::Bytes(bytes))
        })
        .ok_or(not_data())
}

/// The array's length, when the value is an array.
pub(super) fn array_length<'h>(
    vm: &'h VM,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &HandleScope<'_>,
    array: Handle<'_, Object>,
) -> Option<i64> {
    let name = name_handle(vm, heap, scope, LENGTH_PROPERTY);
    Object::get_property(
        vm,
        heap,
        state,
        array.erase(),
        array.erase(),
        name.erase(),
        false,
    )
    .ok()
    .and_then(|len| len.to_i64())
}

/// The array's element `i`, as a value.
pub(super) fn array_element<'h>(
    vm: &'h VM,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &HandleScope<'_>,
    array: Handle<'_, Object>,
    i: i64,
) -> Option<Tagged<'h, Value>> {
    let digits = i.to_string();
    let name = name_handle(vm, heap, scope, &digits);
    Object::get_property(
        vm,
        heap,
        state,
        array.erase(),
        array.erase(),
        name.erase(),
        false,
    )
    .ok()
}

/// The encoding argument of a read: a string, or an object's
/// `encoding`. An empty string is no encoding (Node answers the
/// bytes); a value that is not a string is Node's invalid-value error.
pub(super) fn encoding_name(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<Option<String>, FsError> {
    if let Some(name) = text(heap, args, index) {
        return Ok(Some(name));
    }
    // nothing passed, or null or undefined in its place: no encoding named
    if args.len() <= index {
        return Ok(None);
    }
    let named = args.get_handle(heap, index).as_tagged(heap).raw();
    let unnamed = [
        vm.known().undefined.get(heap).raw(),
        vm.known().null.get(heap).raw(),
    ];
    if unnamed.contains(&named) {
        return Ok(None);
    }
    state.handle_scope(|scope| -> Result<Option<String>, FsError> {
        let value = args.get_handle(heap, index).as_tagged(heap);
        let options = scope
            .cast::<Object>(heap, value)
            .ok_or_else(|| not_a_path(ARGUMENT_OPTIONS))?;
        let name = name_handle(vm, heap, &scope, ENCODING_PROPERTY);
        let property = Object::get_property(
            vm,
            heap,
            state,
            options.erase(),
            options.erase(),
            name.erase(),
            false,
        )
        .ok()
        .ok_or_else(|| not_a_path(ARGUMENT_OPTIONS))?;
        let rooted = scope.handle(property);
        if let Some(named) = vm::StringRef::try_from(&*heap, rooted.as_tagged(heap)) {
            // the property is a string when an encoding is named
            let name = named.to_rust_string(heap);
            // an empty one is no encoding at all
            return Ok((!name.is_empty()).then_some(name));
        }
        match rooted.as_tagged(heap).raw().to_i64() {
            // a number is a value that is not a string: refused, as
            // Node refuses it
            Some(shown) => Err(invalid_encoding(&shown.to_string())),
            // undefined, null, an object: no encoding named
            None => Ok(None),
        }
    })
}

/// The bytes as the encoding's string, Node's own decodings: `utf8`
/// and its spellings, `latin1`/`binary`, `ascii`, `hex`, `base64`.
/// Everything else is refused, as Node refuses what it does not know.
/// The two byte-to-text encodings are their crates': standard base64,
/// padded, and lowercase hex.
pub(super) fn decode(bytes: &[u8], encoding: &str) -> Result<String, FsError> {
    match encoding.to_lowercase().as_str() {
        "utf8" | "utf-8" => Ok(String::from_utf8_lossy(bytes).into_owned()),
        "latin1" | "binary" => Ok(bytes.iter().map(|byte| char::from(*byte)).collect()),
        "ascii" => Ok(bytes
            .iter()
            .map(|byte| char::from(byte & ASCII_MASK))
            .collect()),
        "hex" => Ok(hex::encode(bytes)),
        "base64" => Ok(STANDARD.encode(bytes)),
        _ => Err(invalid_encoding(&format!("'{encoding}'"))),
    }
}

/// Node's base64 on the way in: any length of padding, or none, and
/// the last digits' leftover bits ignored.
static LENIENT_BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// The bytes a write sends: the content in its encoding, as Node puts
/// it. An array of bytes goes as it is — Node ignores the encoding for
/// a Buffer. A string is UTF-8 without an encoding; `latin1`, `binary`
/// and `ascii` keep each character's low byte; `hex` and `base64` are
/// decoded as Node decodes them, leniently — hex stops at the first
/// character that is no digit of it, and base64 skips what is not a
/// digit of it and stops at its padding.
pub(super) fn encode(content: Content, encoding: Option<String>) -> Result<Vec<u8>, FsError> {
    let text = match content {
        Content::Bytes(bytes) => return Ok(bytes),
        Content::Text(text) => text,
    };
    let Some(encoding) = encoding else {
        return Ok(text.into_bytes());
    };
    match encoding.to_lowercase().as_str() {
        "utf8" | "utf-8" => Ok(text.into_bytes()),
        "latin1" | "binary" | "ascii" => Ok(text.encode_utf16().map(|unit| unit as u8).collect()),
        "hex" => Ok(hex_bytes(&text)),
        "base64" | "base64url" => Ok(base64_bytes(&text)),
        _ => Err(invalid_encoding(&format!("'{encoding}'"))),
    }
}

/// The leading run of hex digits, two to a byte; a last digit without
/// a partner makes nothing.
fn hex_bytes(text: &str) -> Vec<u8> {
    let digits: String = text.chars().take_while(char::is_ascii_hexdigit).collect();
    let paired = digits.len() - digits.len() % HEX_DIGITS_PER_BYTE;
    hex::decode(&digits[..paired]).unwrap_or_default()
}

/// Node's base64: the digits until the padding, in either alphabet, the
/// leftover digits of a group making nothing.
fn base64_bytes(text: &str) -> Vec<u8> {
    let digits: String = text
        .chars()
        .take_while(|c| *c != BASE64_PAD)
        .filter_map(|c| match c {
            URLSAFE_PLUS => Some(BASE64_PLUS),
            URLSAFE_SLASH => Some(BASE64_SLASH),
            c if c.is_ascii_alphanumeric() || c == BASE64_PLUS || c == BASE64_SLASH => Some(c),
            _ => None,
        })
        .collect();
    let digits = match digits.len() % BASE64_DIGITS_PER_GROUP {
        BASE64_DIGITS_MAKING_NOTHING => &digits[..digits.len() - BASE64_DIGITS_MAKING_NOTHING],
        _ => digits.as_str(),
    };
    LENIENT_BASE64.decode(digits).unwrap_or_default()
}

/// A string option of the options argument: `options.name`, when it is
/// a string.
pub(super) fn option_string(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &str,
) -> Option<String> {
    if args.len() <= index {
        return None;
    }
    state.handle_scope(|scope| {
        let value = args.get_handle(heap, index).as_tagged(heap);
        let options = scope.cast::<Object>(heap, value)?;
        let property = name_handle(vm, heap, &scope, name);
        let read = Object::get_property(
            vm,
            heap,
            state,
            options.erase(),
            options.erase(),
            property.erase(),
            false,
        )
        .ok()?;
        // the word is read before the shared string read
        let rooted = scope.handle(read);
        let named = vm::StringRef::try_from(&*heap, rooted.as_tagged(heap))?;
        Some(named.to_rust_string(heap))
    })
}

/// A number option of the options argument: `options.name`, when it is
/// a whole number.
pub(super) fn option_number(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &str,
) -> Option<i64> {
    if args.len() <= index {
        return None;
    }
    state.handle_scope(|scope| {
        let value = args.get_handle(heap, index).as_tagged(heap);
        let options = scope.cast::<Object>(heap, value)?;
        let property = name_handle(vm, heap, &scope, name);
        Object::get_property(
            vm,
            heap,
            state,
            options.erase(),
            options.erase(),
            property.erase(),
            false,
        )
        .ok()?
        .to_i64()
    })
}

/// A flag of the options argument: `options.name`.
pub(super) fn option_flag(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    flag: &str,
) -> bool {
    if args.len() <= index {
        return false;
    }
    state.handle_scope(|scope| {
        let value = args.get_handle(heap, index).as_tagged(heap);
        let Some(options) = scope.cast::<Object>(heap, value) else {
            return false;
        };
        // the boolean's word is read before the mutable property read
        let truth = vm.known().true_object.get(heap).raw();
        let name = name_handle(vm, heap, &scope, flag);
        Object::get_property(
            vm,
            heap,
            state,
            options.erase(),
            options.erase(),
            name.erase(),
            false,
        )
        .ok()
        .map(|value| truthy(truth, value))
        .unwrap_or(false)
    })
}

/// Whether a property value answers true: the boolean object's word,
/// or a nonzero number.
pub(super) fn truthy(truth: Value, value: Tagged<'_, Value>) -> bool {
    if let Some(number) = value.to_i64() {
        return number != 0;
    }
    value == truth
}
