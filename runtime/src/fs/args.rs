//! Reading the arguments a call was given, as Node reads them: a path,
//! a whole number, a mode, the content of a write and its encoding,
//! the options object and its properties. An argument Node refuses is
//! refused with Node's error (`errors.rs`), in Node's words
//! (`values.rs`); which call checks which argument first is Node's own
//! order, and is kept where the call is (`natives.rs`).
//!
//! A value is read out of the heap under a borrow, so each reader roots
//! its argument in a handle scope before it uses the heap again
//! ([`argument`]).

use base64::engine::general_purpose::{
    GeneralPurpose, GeneralPurposeConfig, STANDARD, URL_SAFE_NO_PAD,
};
use base64::engine::DecodePaddingMode;
use base64::Engine as _;
use vm::{
    Args, Handle, HandleScope, Heap, Object, PropertyDescriptor, SlotName, Tagged, ThreadState,
    Value, VM,
};

use super::errors::{
    binding_mode_out_of_range, flags_out_of_range, invalid_encoding, invalid_flags,
    len_beyond_safe, not_a, not_a_data, not_a_mode, not_a_time, not_an_object, not_an_option_mode,
    not_options, not_whole, null_byte_path, option_mode_not_a_number, option_not_a,
    option_not_boolean, out_of_range, unknown_bytes_encoding, FsError,
};
use super::flags::{bits_flags, parse_flags, OpenFlags, FLAG_BITS_RANGE};
use super::objects::name_handle;
use super::values::{self, Kind};
use super::*;

/// The data of a write, as the script gave it: a string's UTF-16 units,
/// or an array of numbers.
pub(super) enum Content {
    Text(Vec<u16>),
    Bytes(Vec<u8>),
}

/// A path as a call takes it: its name, or — for the three whole-file
/// calls — the number of a descriptor (Node's `isInt32`).
pub(super) enum Target {
    Path(String),
    Descriptor(i64),
}

/// An encoding as the options name one: none named, the bytes
/// themselves (`buffer`), or a name Node knows. `Unspecified` is the
/// options that name no encoding at all — absent, null, or a function —
/// for which each call has a default of its own: a write's is `utf8`, a
/// read's is none.
#[derive(Clone, PartialEq)]
pub(super) enum Encoding {
    Unspecified,
    None,
    Bytes,
    Text(String),
}

impl Encoding {
    /// Whether the name is `utf8` or `utf-8` as the script spelled it:
    /// Node takes a path of its own for those, and no other spelling.
    pub(super) fn is_utf8(&self) -> bool {
        match self {
            Self::Text(name) => name == UNNAMED_ENCODING || name == UTF8_DASHED,
            _ => false,
        }
    }
}

/// Text as the engine keeps a string: a byte to a character, or UTF-16
/// units — which keep an unpaired surrogate, as `ucs2` reads one.
pub(super) enum Text {
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

/// The value of argument `index`, read with `with`. The value is rooted
/// in a scope of its own, so the heap can be used again while it is
/// read. `None` when the call gave no such argument.
pub(super) fn argument<R>(
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    with: impl FnOnce(&mut Heap, &HandleScope<'_>, Handle<'_, Value>) -> R,
) -> Option<R> {
    (args.len() > index).then(|| {
        state.handle_scope(|scope| {
            let rooted = scope.handle(args.get_handle(heap, index).as_tagged(heap));
            with(heap, &scope, rooted)
        })
    })
}

/// Argument `index` of a call, when it is a small whole number.
pub(super) fn number(
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Option<i64> {
    argument(heap, state, args, index, |heap, _scope, rooted| {
        rooted.as_tagged(heap).to_i64()
    })
    .flatten()
}

/// The kind of argument `index`; `None` when the call gave none.
pub(super) fn kind_of(
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Option<Kind> {
    argument(heap, state, args, index, |heap, _scope, rooted| {
        values::kind(heap, rooted.as_tagged(heap))
    })
}

/// Whether argument `index` names nothing: absent, or null or undefined.
fn unnamed(heap: &mut Heap, state: &ThreadState, args: &Args, index: usize) -> bool {
    matches!(
        kind_of(heap, state, args, index),
        None | Some(Kind::Undefined | Kind::Null)
    )
}

/// Node's type error for argument `index`, naming what it received.
pub(super) fn not_that(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &str,
    expected: &str,
) -> FsError {
    not_a(
        what,
        expected,
        &argument(heap, state, args, index, |heap, _scope, rooted| {
            values::received(vm, heap, state, rooted)
        })
        .unwrap_or_else(|| SHOWN_UNDEFINED.to_string()),
    )
}

/// A path argument, as the script named it: a string without a null
/// byte, which never reaches the kernel. Anything else is Node's type
/// error for the argument.
pub(super) fn path(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &str,
) -> Result<String, FsError> {
    match kind_of(heap, state, args, index) {
        Some(Kind::String) => {
            let named = argument(heap, state, args, index, |heap, _scope, rooted| {
                values::string(heap, rooted.as_tagged(heap)).unwrap_or_default()
            })
            .unwrap_or_default();
            check_no_null(&named, what)?;
            Ok(named)
        }
        _ => Err(not_that(vm, heap, state, args, index, what, PATH_TYPES)),
    }
}

/// The first argument, the path.
pub(super) fn path_argument(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
) -> Result<String, FsError> {
    path(vm, heap, state, args, FIRST_ARGUMENT, ARGUMENT_PATH)
}

/// A second path, as the script named it.
pub(super) fn dest_argument(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &str,
) -> Result<String, FsError> {
    path(vm, heap, state, args, index, what)
}

/// A path or a descriptor, where Node takes either: `readFileSync` and
/// its two write calls. The number of an open file stands in a path's
/// place when it is an integer a C int holds (Node's `isInt32`); a
/// fraction or a wider number is no path either, and gets the path's
/// own error.
pub(super) fn file(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    what: &str,
) -> Result<Target, FsError> {
    match kind_of(heap, state, args, FIRST_ARGUMENT) {
        Some(Kind::Number) => {
            argument(heap, state, args, FIRST_ARGUMENT, |heap, _scope, rooted| {
                let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
                is_int32(number).then_some(Target::Descriptor(number as i64))
            })
            .flatten()
            .ok_or_else(|| not_that(vm, heap, state, args, FIRST_ARGUMENT, what, PATH_TYPES))
        }
        Some(Kind::String) => path(vm, heap, state, args, FIRST_ARGUMENT, what).map(Target::Path),
        _ => Err(not_that(
            vm,
            heap,
            state,
            args,
            FIRST_ARGUMENT,
            what,
            PATH_TYPES,
        )),
    }
}

/// Node's `isInt32`: a number that is an integer a C int holds.
fn is_int32(number: f64) -> bool {
    number.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number)
}

/// The byte no path may carry.
const NULL_BYTE: char = '\0';

/// A path's null-byte check, at the door.
pub(super) fn check_no_null(path: &str, what: &str) -> Result<(), FsError> {
    if path.contains(NULL_BYTE) {
        return Err(null_byte_path(what, path));
    }
    Ok(())
}

/// A whole number, as Node checks one: a number with no fraction. A
/// fraction, `NaN` or infinity is out of range.
pub(super) fn whole(what: &'static str, number: f64) -> Result<i64, FsError> {
    if !number.is_finite() || number.fract() != 0.0 {
        return Err(not_whole(what, &values::number_text(number, true)));
    }
    Ok(number as i64)
}

/// The number argument `index` names, when it names one: whole, as Node
/// insists — kept as the number the script gave, for a range is checked
/// against that and a message shows it. `None` when it names nothing —
/// absent, or undefined.
fn whole_number(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &'static str,
) -> Result<Option<f64>, FsError> {
    match kind_of(heap, state, args, index) {
        None | Some(Kind::Undefined) => Ok(None),
        Some(Kind::Number) => {
            let number = argument(heap, state, args, index, |heap, _scope, rooted| {
                rooted.as_tagged(heap).as_number(heap).unwrap_or_default()
            })
            .unwrap_or_default();
            let _ = whole(what, number)?;
            Ok(Some(number))
        }
        _ => Err(not_that(vm, heap, state, args, index, what, NUMBER_TYPE)),
    }
}

/// A whole number the call insists on: named, and a number.
fn insisted(
    named: Option<f64>,
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &'static str,
) -> Result<f64, FsError> {
    named.ok_or_else(|| not_that(vm, heap, state, args, index, what, NUMBER_TYPE))
}

/// A descriptor's number: a whole number from zero to the kernel's
/// largest — and a number to begin with, as Node insists.
pub(super) fn descriptor(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<i64, FsError> {
    let named = whole_number(vm, heap, state, args, index, ARGUMENT_FD)?;
    let fd = insisted(named, vm, heap, state, args, index, ARGUMENT_FD)?;
    if DESCRIPTOR_LIMITS.contains(&fd) {
        Ok(fd as i64)
    } else {
        // never separated: this one message Node builds outside its
        // JavaScript, where the separators are put in
        Err(out_of_range(
            ARGUMENT_FD,
            DESCRIPTOR_RANGE_WORDS,
            &values::number_text(fd, false),
        ))
    }
}

/// The `uid` and `gid` a call names, each a whole number within the
/// kernel's range — `-1` leaving the owner as it is.
pub(super) fn ids(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<(i64, i64), FsError> {
    let uid = whole_number(vm, heap, state, args, index, ARGUMENT_UID)?;
    let uid = insisted(uid, vm, heap, state, args, index, ARGUMENT_UID)?;
    let gid = whole_number(vm, heap, state, args, index + 1, ARGUMENT_GID)?;
    let gid = insisted(gid, vm, heap, state, args, index + 1, ARGUMENT_GID)?;
    for (what, number) in [(ARGUMENT_UID, uid), (ARGUMENT_GID, gid)] {
        if !ID_LIMITS.contains(&number) {
            return Err(out_of_range(
                what,
                ID_RANGE_WORDS,
                &values::number_text(number, true),
            ));
        }
    }
    Ok((uid as i64, gid as i64))
}

/// A length to truncate to: a number JavaScript counts exactly, which
/// a negative one has zero for — and a number to begin with, as Node
/// insists. Nothing named is the call's zero; `null` is not nothing, as
/// Node counts it.
pub(super) fn len(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<i64, FsError> {
    match kind_of(heap, state, args, index) {
        None | Some(Kind::Undefined) => Ok(NO_SIZE),
        Some(Kind::Number) => argument(heap, state, args, index, |heap, _scope, rooted| {
            let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
            let shown = values::number_text(number, true);
            if !number.is_finite() || number.fract() != 0.0 {
                return Err(not_whole(ARGUMENT_LEN, &shown));
            }
            let exact = number as i64;
            if !(-SAFE_INTEGER..=SAFE_INTEGER).contains(&exact) {
                return Err(len_beyond_safe(&shown));
            }
            Ok(exact.max(NO_SIZE))
        })
        .unwrap_or(Ok(NO_SIZE)),
        _ => Err(not_that(
            vm,
            heap,
            state,
            args,
            index,
            ARGUMENT_LEN,
            NUMBER_TYPE,
        )),
    }
}

/// The `mode` of `accessSync` and `copyFileSync`, which the binding
/// narrows itself: nothing named is none of the bits; a number is cut
/// to its whole part and must be one of the eight; anything else is
/// refused in the binding's own words.
pub(super) fn binding_mode(
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<i32, FsError> {
    match kind_of(heap, state, args, index) {
        None | Some(Kind::Undefined | Kind::Null) => Ok(DEFAULT_BINDING_MODE),
        Some(Kind::Number) => argument(heap, state, args, index, |heap, _scope, rooted| {
            let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
            if !number.is_finite() {
                return Err(binding_mode_out_of_range(false));
            }
            let cut = number.trunc();
            if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&cut) {
                return Err(binding_mode_out_of_range(true));
            }
            let narrow = cut as i32;
            if !BINDING_MODE_RANGE.contains(&narrow) {
                return Err(binding_mode_out_of_range(true));
            }
            Ok(narrow)
        })
        .unwrap_or(Ok(DEFAULT_BINDING_MODE)),
        _ => Err(FsError::new(
            INVALID_ARG_CODE,
            BINDING_MODE_MESSAGE.to_string(),
        )),
    }
}

/// The mode argument `index` names, when the call insists on one — as
/// `chmodSync` and `fchmodSync` do: a whole number in the kernel's
/// range, or a string of octal digits. Nothing named is not a number,
/// as Node counts it.
pub(super) fn mode(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<u32, FsError> {
    match argument(heap, state, args, index, |heap, _scope, rooted| {
        mode_value(vm, heap, state, rooted, false, true)
    }) {
        Some(Ok(Some(mode))) => Ok(mode),
        // nothing named is not a number, as Node counts it
        Some(Ok(None)) | None => Err(not_a(ARGUMENT_MODE, NUMBER_TYPE, SHOWN_UNDEFINED)),
        Some(Err(error)) => Err(error),
    }
}

/// The same, with a default for none named — as `openSync` has it.
pub(super) fn mode_or(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    default: u32,
) -> Result<u32, FsError> {
    match kind_of(heap, state, args, index) {
        None | Some(Kind::Undefined | Kind::Null) => Ok(default),
        _ => mode(vm, heap, state, args, index),
    }
}

/// The `mode` property of an options object, with a default for one the
/// options do not name. An error speaks of the property, where Node's
/// does (`mkdirSync`), or of the argument (the write calls).
pub(super) fn option_mode(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    in_options: bool,
    default: u32,
) -> Result<u32, FsError> {
    option(
        vm,
        heap,
        state,
        args,
        Place::any(index, MODE_OPTION),
        |heap, state, rooted| match values::kind(heap, rooted.as_tagged(heap)) {
            Kind::Undefined => Ok(None),
            // a null is nothing where a default stands ready (`value ??= def`), and not one where the options name it
            _ => mode_value(vm, heap, state, rooted, in_options, in_options),
        },
    )
    .and_then(|found| found.transpose())
    .map(|found| found.flatten())
    .map(|found| found.unwrap_or(default))
}

/// The lowest octal digit, and the highest.
const OCTAL_LOW_DIGIT: u8 = b'0';
const OCTAL_HIGH_DIGIT: u8 = b'7';
/// The radix an octal digit has, and an empty sum.
const OCTAL_RADIX: f64 = 8.0;
const NO_DIGITS: f64 = 0.0;

/// A mode's value, once the argument is known to name one. `in_options`
/// makes an error speak of the options' property; `required` refuses
/// the nothing a null is.
fn mode_value(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    rooted: Handle<'_, Value>,
    in_options: bool,
    required: bool,
) -> Result<Option<u32>, FsError> {
    let what = if in_options {
        OPTION_MODE
    } else {
        ARGUMENT_MODE
    };
    let not_a_number = |received: &str| {
        if in_options {
            option_mode_not_a_number(received)
        } else {
            not_a(ARGUMENT_MODE, NUMBER_TYPE, received)
        }
    };
    match values::kind(heap, rooted.as_tagged(heap)) {
        Kind::Undefined | Kind::Null if !required => Ok(None),
        Kind::Undefined | Kind::Null => Err(not_a_number(SHOWN_UNDEFINED)),
        Kind::Number => {
            let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
            let shown = values::number_text(number, true);
            if !number.is_finite() || number.fract() != 0.0 {
                return Err(not_whole(what, &shown));
            }
            if !MODE_RANGE.contains(&(number as i64)) {
                return Err(out_of_range(what, MODE_RANGE_WORDS, &shown));
            }
            Ok(Some(number as u32))
        }
        Kind::String => {
            let digits = values::string(heap, rooted.as_tagged(heap)).unwrap_or_default();
            let is_octal = !digits.is_empty()
                && digits
                    .bytes()
                    .all(|digit| (OCTAL_LOW_DIGIT..=OCTAL_HIGH_DIGIT).contains(&digit));
            if !is_octal {
                return Err(if in_options {
                    not_an_option_mode(&values::quoted(&digits))
                } else {
                    not_a_mode(&values::quoted(&digits))
                });
            }
            // what the digits spell, as JavaScript's own `parseInt` reads it
            let parsed = match i128::from_str_radix(&digits, OCTAL) {
                Ok(exact) => exact as f64,
                // wider than any integer Rust counts: summed as a double,
                // and out of range either way
                Err(_) => digits.bytes().fold(NO_DIGITS, |value, digit| {
                    value * OCTAL_RADIX + f64::from(digit - OCTAL_LOW_DIGIT)
                }),
            };
            if !MODE_RANGE.contains(&(parsed as i64)) {
                return Err(out_of_range(
                    what,
                    MODE_RANGE_WORDS,
                    &values::number_text(parsed, true),
                ));
            }
            Ok(Some(parsed as u32))
        }
        _ => Err(not_a_number(&values::received(vm, heap, state, rooted))),
    }
}

/// A time as Node takes it (`toUnixTimestamp`): a number of seconds — a
/// negative one is now — a date, or a text that reads as a number,
/// which a negative one keeps. `NaN`, infinity, or a value of another
/// kind is Node's type error for the time, named as the call names it.
pub(super) fn time(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &'static str,
) -> Result<libc::timespec, FsError> {
    match kind_of(heap, state, args, index) {
        Some(Kind::Number) => argument(heap, state, args, index, |heap, _scope, rooted| {
            let seconds = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
            match seconds {
                // a negative number of seconds is now, as the kernel is asked
                negative if negative.is_sign_negative() => Some(seconds_of(f64::NAN)),
                finite if finite.is_finite() => Some(seconds_of(finite)),
                _ => None,
            }
        })
        .flatten(),
        Some(Kind::Date) => argument(heap, state, args, index, |heap, _scope, rooted| {
            let milliseconds = values::date_time(heap, rooted.as_tagged(heap)).unwrap_or_default();
            Some(seconds_of(milliseconds / MILLISECONDS_PER_SECOND))
        })
        .flatten(),
        Some(Kind::String) => argument(heap, state, args, index, |heap, _scope, rooted| {
            // a text that reads as a number — `+time == time` — and only one
            rooted
                .as_tagged(heap)
                .to_number(heap)
                .filter(|seconds| !seconds.is_nan())
                .map(seconds_of)
        })
        .flatten(),
        _ => None,
    }
    .ok_or_else(|| refused_time(vm, heap, state, args, index, what))
}

/// A number of seconds as the kernel's time: the whole seconds below
/// it, and the fraction as nanoseconds, cut short — libuv's split. A
/// time that is no number at all — an invalid date's, or a negative
/// number of seconds — is now; one no `time_t` holds is what an x86
/// cast makes of it, which the kernel refuses.
fn seconds_of(seconds: f64) -> libc::timespec {
    if !seconds.is_finite() {
        return libc::timespec {
            tv_sec: NONE_LEFT,
            tv_nsec: TIME_NOW,
        };
    }
    let whole = seconds.floor().abs();
    let fits = (i64::MIN as f64..=i64::MAX as f64).contains(&whole);
    let left = if fits { whole as i64 } else { i64::MIN };
    let fraction = seconds - left as f64;
    libc::timespec {
        tv_sec: left,
        tv_nsec: (fraction * NANOSECONDS_PER_SECOND) as libc::c_long,
    }
}

/// Node's type error for a time it cannot take, naming what it received.
fn refused_time(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    what: &'static str,
) -> FsError {
    // an argument the call never gave is received as `undefined`
    not_a_time(
        what,
        &argument(heap, state, args, index, |heap, _scope, rooted| {
            values::received(vm, heap, state, rooted)
        })
        .unwrap_or_else(|| SHOWN_UNDEFINED.to_string()),
    )
}

/// The two times a call names, in the order it names them.
pub(super) fn times(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    names: [&'static str; TIMES_OF_A_CALL],
) -> Result<[libc::timespec; TIMES_OF_A_CALL], FsError> {
    let atime = time(vm, heap, state, args, index, names[FIRST_ARGUMENT])?;
    let mtime = time(vm, heap, state, args, index + 1, names[SECOND_ARGUMENT])?;
    Ok([atime, mtime])
}

/// The encoding argument of a read, a write, a listing or a real path:
/// the options, as Node's `getOptions` reads them. A string is the
/// encoding; an object's `encoding` is it. An empty string is no
/// encoding (Node answers the bytes); `buffer` is the bytes themselves;
/// any other name must be one Node knows. A value that is not a string
/// there is Node's invalid-value error, and an argument of another kind
/// altogether — save a function, which is nothing — is its options
/// error.
pub(super) fn encoding_name(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<Encoding, FsError> {
    match kind_of(heap, state, args, index) {
        None | Some(Kind::Undefined | Kind::Null | Kind::Function) => Ok(Encoding::Unspecified),
        Some(Kind::String) => argument(heap, state, args, index, |heap, _scope, rooted| {
            encoding_of(heap, rooted.as_tagged(heap))
        })
        .unwrap_or(Ok(Encoding::None)),
        Some(Kind::Array | Kind::Date | Kind::Object) => option(
            vm,
            heap,
            state,
            args,
            Place::any(index, ENCODING_PROPERTY),
            |heap, state, rooted| match values::kind(heap, rooted.as_tagged(heap)) {
                Kind::Undefined | Kind::Null => Ok(Encoding::None),
                Kind::String => encoding_of(heap, rooted.as_tagged(heap)),
                _ => Err(invalid_encoding(&values::shown(vm, heap, state, rooted))),
            },
        )
        .and_then(|found| found.transpose())
        .map(|found| found.unwrap_or(Encoding::None)),
        Some(_) => Err(not_options(
            &argument(heap, state, args, index, |heap, _scope, rooted| {
                values::received(vm, heap, state, rooted)
            })
            .unwrap_or_default(),
        )),
    }
}

/// An encoding's name as the script gave it: an empty one is none,
/// `buffer` is the bytes, and any other must be one Node knows — in any
/// capitalisation of it.
fn encoding_of(heap: &Heap, rooted: Tagged<'_, Value>) -> Result<Encoding, FsError> {
    let name = values::string(heap, rooted).unwrap_or_default();
    match name.as_str() {
        "" => Ok(Encoding::None),
        BYTES_ENCODING => Ok(Encoding::Bytes),
        _ => {
            check_encoding(&name)?;
            Ok(Encoding::Text(name))
        }
    }
}

/// Whether `name` is an encoding Node knows: the byte-to-character
/// ones, the two-byte ones, and the two that turn bytes into digits.
/// Any capitalisation of a name is the name.
pub(super) fn check_encoding(name: &str) -> Result<(), FsError> {
    match name.to_lowercase().as_str() {
        "utf8" | "utf-8" | "latin1" | "binary" | "ascii" | "ucs2" | "ucs-2" | "utf16le"
        | "utf-16le" | "hex" | "base64" | "base64url" => Ok(()),
        _ => Err(invalid_encoding(&values::quoted(name))),
    }
}

/// The bytes as the encoding's string, Node's own decodings. A
/// byte-to-character encoding is the bytes as they are — `ascii` keeps
/// seven bits of each; the two-byte ones are UTF-16 units, a last byte
/// without a partner making nothing; `utf8` replaces what it cannot
/// read; `hex` and the base64 pair are the digits.
pub(super) fn decode(bytes: &[u8], encoding: &str) -> Result<Text, FsError> {
    match encoding.to_lowercase().as_str() {
        "utf8" | "utf-8" => {
            let text = String::from_utf8_lossy(bytes);
            Ok(if text.is_ascii() {
                Text::Latin1(text.as_bytes().to_vec())
            } else {
                Text::Utf16(text.encode_utf16().collect())
            })
        }
        "latin1" | "binary" => Ok(Text::Latin1(bytes.to_vec())),
        "ascii" => Ok(Text::Latin1(
            bytes.iter().map(|byte| byte & ASCII_MASK).collect(),
        )),
        "ucs2" | "ucs-2" | "utf16le" | "utf-16le" => Ok(Text::Utf16(
            bytes
                .as_chunks::<BYTES_PER_UNIT>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect(),
        )),
        "hex" => Ok(Text::Latin1(hex::encode(bytes).into_bytes())),
        "base64" => Ok(Text::Latin1(STANDARD.encode(bytes).into_bytes())),
        "base64url" => Ok(Text::Latin1(URL_SAFE_NO_PAD.encode(bytes).into_bytes())),
        _ => Err(invalid_encoding(&values::quoted(encoding))),
    }
}

/// The bytes a write sends: the content in its encoding, as Node puts
/// it. An array of bytes goes as it is — Node ignores the encoding for
/// a Buffer. A string is UTF-8 without an encoding; `latin1`, `binary`
/// and `ascii` keep each character's low byte; the two-byte encodings
/// are its units as they lie in a file; `hex`, `base64` and
/// `base64url` are decoded as Node decodes them, leniently — hex stops
/// at the first character that is no digit of it, and base64 skips
/// what is not a digit of it and stops at its padding. The `buffer`
/// encoding makes nothing: Node refuses it here.
pub(super) fn encode(content: &Content, encoding: &Encoding) -> Result<Vec<u8>, FsError> {
    let units = match content {
        Content::Bytes(bytes) => return Ok(bytes.clone()),
        Content::Text(units) => units,
    };
    let name = match encoding {
        Encoding::None | Encoding::Unspecified => UNNAMED_ENCODING,
        Encoding::Bytes => return Err(unknown_bytes_encoding()),
        Encoding::Text(name) => name.as_str(),
    };
    match name.to_lowercase().as_str() {
        "utf8" | "utf-8" => Ok(String::from_utf16_lossy(units).into_bytes()),
        "latin1" | "binary" | "ascii" => Ok(units.iter().map(|unit| *unit as u8).collect()),
        "ucs2" | "ucs-2" | "utf16le" | "utf-16le" => {
            Ok(units.iter().flat_map(|unit| unit.to_le_bytes()).collect())
        }
        // hex's digits are read off the low bytes, as `latin1` writes
        // them; base64's are read off the characters: an ASCII digit
        // is a digit, `=` ends the run, every other character — a
        // non-ASCII one, a surrogate among them — is skipped, as
        // node's decoder does (measured 2026-12-16, on the runner
        // image that rolled that day; node 18 had stopped at the
        // first character that was no digit)
        "hex" | "base64" | "base64url" => {
            let low: Vec<u8> = units.iter().map(|unit| *unit as u8).collect();
            match name.to_lowercase().as_str() {
                "hex" => Ok(hex_bytes(&low)),
                _ => Ok(base64_bytes(units)),
            }
        }
        _ => Err(invalid_encoding(&values::quoted(name))),
    }
}

/// The leading run of hex digits, two to a byte; a last digit without
/// a partner makes nothing.
fn hex_bytes(text: &[u8]) -> Vec<u8> {
    let leading: Vec<u8> = text
        .iter()
        .copied()
        .take_while(u8::is_ascii_hexdigit)
        .collect();
    let paired = leading.len() - leading.len() % HEX_DIGITS_PER_BYTE;
    hex::decode(&leading[..paired]).unwrap_or_default()
}

/// Node's base64 on the way in: any length of padding, or none, and
/// the last digits' leftover bits ignored.
static LENIENT_BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// The bytes a base64 text spells: the digits until the padding
/// (`BASE64_PAD` ends them), each in either alphabet — `base64` and
/// `base64url` read the same digits — and every other character
/// skipped, whatever its width: a non-ASCII unit and a surrogate are
/// not `latin1`'s low byte here (a surrogate's low byte is `=`, which
/// would end the run as padding does); the leftover digits of a group
/// make nothing, one digit none.
fn base64_bytes(units: &[u16]) -> Vec<u8> {
    let digits: Vec<u8> = units
        .iter()
        .copied()
        .take_while(|unit| *unit != u16::from(BASE64_PAD))
        .filter_map(|unit| {
            let written = unit as u8;
            match unit {
                unit if unit < u16::from(ASCII_LIMIT) => match written {
                    URLSAFE_PLUS => Some(BASE64_PLUS),
                    URLSAFE_SLASH => Some(BASE64_SLASH),
                    written
                        if written.is_ascii_alphanumeric()
                            || written == BASE64_PLUS
                            || written == BASE64_SLASH =>
                    {
                        Some(written)
                    }
                    _ => None,
                },
                // a character beyond ASCII is no digit and no padding:
                // skipped, whatever its code
                _ => None,
            }
        })
        .collect();
    let whole = match digits.len() % BASE64_DIGITS_PER_GROUP {
        BASE64_DIGITS_MAKING_NOTHING => &digits[..digits.len() - BASE64_DIGITS_MAKING_NOTHING],
        _ => &digits[..],
    };
    LENIENT_BASE64.decode(whole).unwrap_or_default()
}

/// Argument `index` of a call, when it is a string.
pub(super) fn text(
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Option<String> {
    argument(heap, state, args, index, |heap, _scope, rooted| {
        values::string(heap, rooted.as_tagged(heap))
    })
    .flatten()
}

/// How an option is looked up: on the options object itself, as a
/// spread copies it, or along its prototype chain, as a property read
/// finds it.
#[derive(Clone, Copy)]
pub(super) enum Lookup {
    Own,
    Any,
}

/// Where an option lives: the argument that carries the options, the
/// property's name, and how it is looked up.
#[derive(Clone, Copy)]
pub(super) struct Place {
    at: usize,
    name: &'static str,
    lookup: Lookup,
}

impl Place {
    /// An option read as a property read finds it.
    pub(super) fn any(at: usize, name: &'static str) -> Self {
        Self {
            at,
            name,
            lookup: Lookup::Any,
        }
    }

    /// An option read off the options object itself, as a spread copies
    /// it.
    pub(super) fn own(at: usize, name: &'static str) -> Self {
        Self {
            at,
            name,
            lookup: Lookup::Own,
        }
    }
}

/// The options argument's property, found where `place` says and read
/// with `read` — which sees the property's value, rooted, and the heap
/// after it. `None` when the options are not an object, or do not have
/// the property there.
pub(super) fn option<R>(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    place: Place,
    read: impl FnOnce(&mut Heap, &ThreadState, Handle<'_, Value>) -> R,
) -> Result<Option<R>, FsError> {
    let Place { at, name, lookup } = place;
    if unnamed(heap, state, args, at) {
        return Ok(None);
    }
    Ok(argument(heap, state, args, at, |heap, scope, rooted| {
        let object = scope.cast::<Object>(heap, rooted.as_tagged(heap))?;
        let property = name_handle(vm, heap, scope, name);
        // found, and rooted before the heap is used again
        let found = match lookup {
            Lookup::Any => Object::get_property(
                vm,
                heap,
                state,
                object.erase(),
                object.erase(),
                property.erase(),
                false,
            )
            .ok()
            .map(|found| scope.handle(found)),
            Lookup::Own => own_property(vm, heap, state, scope, object, property),
        }?;
        Some(read(heap, state, found))
    })
    .flatten())
}

/// The options' own property, as a spread copies it: an enumerable data
/// property's value, or a getter's answer — rooted in `scope`.
fn own_property<'h, 's>(
    vm: &'h VM,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &'s HandleScope<'_>,
    object: Handle<'_, Object>,
    property: Handle<'_, SlotName>,
) -> Option<Handle<'s, Value>> {
    let own =
        Object::get_own_property(vm, heap, state, scope, object.erase(), property.erase()).ok()?;
    match own?.desc {
        PropertyDescriptor::Data {
            value,
            enumerable: true,
            ..
        } => Some(value),
        PropertyDescriptor::Accessor {
            enumerable: true, ..
        } => Object::get_property(
            vm,
            heap,
            state,
            object.erase(),
            object.erase(),
            property.erase(),
            false,
        )
        .ok()
        .map(|found| scope.handle(found)),
        _ => None,
    }
}

/// What a lookup that finds nothing means for a boolean option: the
/// default — or, where the options are copied whole, that there is
/// nothing to check.
#[derive(Clone, Copy)]
enum Absent {
    /// `undefined` is the default, and null is refused.
    Undefined,
    /// `undefined` and null are the default.
    Nullish,
}

/// A boolean property of the options: `recursive`, `force`, `flush`.
/// Node insists on a boolean for one the lookup finds.
fn boolean_option(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    place: Place,
    absent: Absent,
) -> Result<bool, FsError> {
    let name = place.name;
    let truth = vm.known().true_object.get(heap).raw();
    option(vm, heap, state, args, place, |heap, state, rooted| {
        let kind = values::kind(heap, rooted.as_tagged(heap));
        let nothing = match absent {
            Absent::Undefined => kind == Kind::Undefined,
            Absent::Nullish => matches!(kind, Kind::Undefined | Kind::Null),
        };
        match (nothing, kind) {
            (true, _) => Ok(false),
            (false, Kind::Boolean) => Ok(rooted.as_tagged(heap).raw() == truth),
            _ => Err(option_not_boolean(
                name,
                &values::received(vm, heap, state, rooted),
            )),
        }
    })
    .and_then(|found| found.transpose())
    .map(Option::unwrap_or_default)
}

/// A boolean property of the options that `undefined` leaves at its
/// default — as `mkdirSync` and `readdirSync` read theirs.
pub(super) fn option_boolean(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &'static str,
) -> Result<bool, FsError> {
    boolean_option(
        vm,
        heap,
        state,
        args,
        Place::any(index, name),
        Absent::Undefined,
    )
}

/// A boolean property of the options that null leaves at its default
/// too — as `readdirSync` reads `recursive`.
pub(super) fn option_boolean_unless_null(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &'static str,
) -> Result<bool, FsError> {
    boolean_option(
        vm,
        heap,
        state,
        args,
        Place::any(index, name),
        Absent::Nullish,
    )
}

/// The `flush` of a write, which null leaves at its default.
pub(super) fn option_flush(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<bool, FsError> {
    boolean_option(
        vm,
        heap,
        state,
        args,
        Place::any(index, FLUSH_OPTION),
        Absent::Nullish,
    )
}

/// The options of the removers, copied whole: every property they own
/// is checked, `undefined` included. `None` when the call gave none.
pub(super) fn own_options(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<Option<()>, FsError> {
    match kind_of(heap, state, args, index) {
        None | Some(Kind::Undefined) => Ok(None),
        Some(Kind::Object | Kind::Date) => Ok(Some(())),
        Some(_) => Err(not_an_object(
            &argument(heap, state, args, index, |heap, _scope, rooted| {
                values::received(vm, heap, state, rooted)
            })
            .unwrap_or_default(),
        )),
    }
}

/// A boolean the options own, or `default` when they own none: a
/// property found must be a boolean, `undefined` included.
fn own_boolean(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    place: Place,
    default: bool,
) -> Result<bool, FsError> {
    let name = place.name;
    let truth = vm.known().true_object.get(heap).raw();
    option(
        vm,
        heap,
        state,
        args,
        place,
        |heap, state, rooted| match values::kind(heap, rooted.as_tagged(heap)) {
            Kind::Boolean => Ok(rooted.as_tagged(heap).raw() == truth),
            _ => Err(option_not_boolean(
                name,
                &values::received(vm, heap, state, rooted),
            )),
        },
    )
    .and_then(|found| found.transpose())
    .map(|found| found.unwrap_or(default))
}

/// What a whole-number option must land in: its range, the range as
/// Node's message spells it, and the call's default.
struct Bounds {
    range: std::ops::RangeInclusive<i64>,
    words: &'static str,
    default: i64,
}

/// A whole number the options own, within `bounds`, or the call's
/// default when they own none.
fn own_whole(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    place: Place,
    bounds: Bounds,
) -> Result<i64, FsError> {
    let named = format!("{ARGUMENT_OPTIONS}.{}", place.name);
    option(
        vm,
        heap,
        state,
        args,
        place,
        |heap, state, rooted| match values::kind(heap, rooted.as_tagged(heap)) {
            Kind::Number => {
                let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
                let shown = values::number_text(number, true);
                if !number.is_finite() || number.fract() != 0.0 {
                    return Err(not_whole(&named, &shown));
                }
                if bounds.range.contains(&(number as i64)) {
                    Ok(number as i64)
                } else {
                    Err(out_of_range(&named, bounds.words, &shown))
                }
            }
            _ => Err(option_not_a(
                place.name,
                NUMBER_TYPE,
                &values::received(vm, heap, state, rooted),
            )),
        },
    )
    .and_then(|found| found.transpose())
    .map(|found| found.unwrap_or(bounds.default))
}

/// A boolean an options object owns, or `false` when it owns none: the
/// six of a `cpSync`.
pub(super) fn own_flag(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &'static str,
) -> Result<bool, FsError> {
    own_boolean(vm, heap, state, args, Place::own(index, name), false)
}

/// A boolean an options object owns, or `default` when it owns none.
pub(super) fn own_flag_or(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &'static str,
    default: bool,
) -> Result<bool, FsError> {
    own_boolean(vm, heap, state, args, Place::own(index, name), default)
}

/// The `recursive` of `rmSync` and `rmdirSync`.
pub(super) fn own_recursive(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<bool, FsError> {
    own_flag(vm, heap, state, args, index, RECURSIVE_OPTION)
}

/// The `force` of `rmSync`.
pub(super) fn own_force(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<bool, FsError> {
    own_flag(vm, heap, state, args, index, FORCE_OPTION)
}

/// The `retryDelay` of the removers, in milliseconds.
pub(super) fn own_retry_delay(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<i64, FsError> {
    own_whole(
        vm,
        heap,
        state,
        args,
        Place::own(index, RETRY_DELAY_OPTION),
        Bounds {
            range: RETRY_DELAY_RANGE,
            words: RETRY_DELAY_RANGE_WORDS,
            default: RETRY_DELAY_NONE,
        },
    )
}

/// The `maxRetries` of the removers.
pub(super) fn own_max_retries(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<i64, FsError> {
    own_whole(
        vm,
        heap,
        state,
        args,
        Place::own(index, MAX_RETRIES_OPTION),
        Bounds {
            range: RETRIES_RANGE,
            words: RETRIES_RANGE_WORDS,
            default: RETRY_AT_MOST,
        },
    )
}

/// Whether the options' property `name` is the boolean `false` itself,
/// and nothing else — as a binding tests `throwIfNoEntry`.
pub(super) fn option_false(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &'static str,
) -> bool {
    let false_object = vm.known().false_object.get(heap).raw();
    option(
        vm,
        heap,
        state,
        args,
        Place::any(index, name),
        |heap, _state, rooted| rooted.as_tagged(heap).raw() == false_object,
    )
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// A property of the options that counts as true when it is truthy, as
/// `withFileTypes` does: anything but `false`, `0`, an empty string,
/// null and undefined.
pub(super) fn option_truthy(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    name: &'static str,
) -> bool {
    option(
        vm,
        heap,
        state,
        args,
        Place::any(index, name),
        |heap, _state, rooted| rooted.as_tagged(heap).is_truthy(heap),
    )
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// The content of a write: a string, or an array of numbers. Anything
/// else is Node's type error for the data.
pub(super) fn content(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<Content, FsError> {
    match kind_of(heap, state, args, index) {
        Some(Kind::String) => Ok(Content::Text(
            argument(heap, state, args, index, |heap, _scope, rooted| {
                values::units(heap, rooted.as_tagged(heap))
            })
            .flatten()
            .unwrap_or_default(),
        )),
        Some(Kind::Array) => argument(heap, state, args, index, |heap, scope, rooted| {
            let array = scope.cast::<Object>(heap, rooted.as_tagged(heap))?;
            let length = array_length(vm, heap, state, scope, array)?;
            let mut bytes = Vec::new();
            for i in 0..length {
                let byte = array_element(vm, heap, state, scope, array, i)?.to_i64()?;
                if !BYTE_RANGE.contains(&byte) {
                    return None;
                }
                bytes.push(byte as u8);
            }
            Some(Content::Bytes(bytes))
        })
        .flatten()
        .ok_or_else(not_a_data),
        _ => Err(not_that(
            vm,
            heap,
            state,
            args,
            index,
            ARGUMENT_DATA,
            DATA_TYPES,
        )),
    }
}

/// An array's length, when the value is an array.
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

/// An array's element `i`, when the value is an array.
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

/// A flag as the options' `flag` names it: a string among Node's
/// spellings, or a number of `O_*` bits. Nothing named, or named null,
/// is the call's own default — and, where the call reads its flag with
/// `||`, so is anything falsy (`falsy_is_none`), an empty string, `0`
/// and `false`.
pub(super) fn flag(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    falsy_is_none: bool,
) -> Result<Option<OpenFlags>, FsError> {
    option(
        vm,
        heap,
        state,
        args,
        Place::any(index, FLAG_OPTION),
        |heap, state, rooted| {
            let kind = values::kind(heap, rooted.as_tagged(heap));
            if falsy_is_none && !rooted.as_tagged(heap).is_truthy(heap) {
                return Ok(None);
            }
            match kind {
                Kind::Undefined | Kind::Null => Ok(None),
                Kind::String => {
                    parse_flags(&values::string(heap, rooted.as_tagged(heap)).unwrap_or_default())
                        .map(Some)
                }
                Kind::Number => {
                    let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
                    let bits = whole(ARGUMENT_FLAGS, number)?;
                    if FLAG_BITS_RANGE.contains(&bits) {
                        bits_flags(bits).map(Some)
                    } else {
                        Err(flags_out_of_range(&values::number_text(number, true)))
                    }
                }
                _ => Err(invalid_flags(&values::shown(vm, heap, state, rooted))),
            }
        },
    )
    .and_then(|found| found.transpose())
    .map(|found| found.flatten())
}
