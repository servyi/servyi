//! What `openSync` asked for: Node's string flags, the numeric `O_*`
//! bits, and the `OpenOptions` they make.

use std::fs::OpenOptions;
use std::ops::RangeInclusive;
use std::os::unix::fs::OpenOptionsExt;

use vm::{Args, Heap, Value, VM};

use super::args::{number, text};
use super::errors::{flags_out_of_range, invalid_flags, FsError};

/// What `openSync` asked for: Node's string flags, or the numeric
/// constants.
#[derive(Clone, Copy)]
pub(super) struct OpenFlags {
    read: bool,
    write: bool,
    create: bool,
    truncate: bool,
    append: bool,
    create_new: bool,
}

impl OpenFlags {
    /// `r`: read only; the file must be there.
    const READ: Self = Self {
        read: true,
        write: false,
        create: false,
        truncate: false,
        append: false,
        create_new: false,
    };
    /// `r+`: read and write; the file must be there.
    const READ_WRITE: Self = Self {
        read: true,
        write: true,
        create: false,
        truncate: false,
        append: false,
        create_new: false,
    };
    /// `w`: write; made if missing, emptied if there.
    const WRITE_NEW: Self = Self {
        read: false,
        write: true,
        create: true,
        truncate: true,
        append: false,
        create_new: false,
    };
    /// `w+`: read and write; made if missing, emptied if there.
    const READ_WRITE_NEW: Self = Self {
        read: true,
        write: true,
        create: true,
        truncate: true,
        append: false,
        create_new: false,
    };
    /// `a`: write at the end; made if missing.
    const APPEND: Self = Self {
        read: false,
        write: true,
        create: true,
        truncate: false,
        append: true,
        create_new: false,
    };
    /// `a+`: read, and write at the end; made if missing.
    const APPEND_READ_WRITE: Self = Self {
        read: true,
        write: true,
        create: true,
        truncate: false,
        append: true,
        create_new: false,
    };

    /// With the `x`: the file must not be there.
    const fn exclusive(self) -> Self {
        Self {
            create_new: true,
            create: false,
            ..self
        }
    }
}

/// The kernel's range for a number of flag bits.
const FLAG_BITS_RANGE: RangeInclusive<i64> = i32::MIN as i64..=i32::MAX as i64;

/// A boolean as Node writes it in a message.
const TRUE_WRITTEN: &str = "true";
const FALSE_WRITTEN: &str = "false";
/// What an argument that is neither a string nor a number is called in
/// the message — Node prints its own inspection of the value, which
/// this runtime does not build.
const NEITHER_STRING_NOR_NUMBER: &str = "a value that is neither a string nor a number";

/// The flags argument: a string among Node's spellings, a whole number
/// of `O_*` bits — or nothing named, which is `r`. Anything else is
/// refused, as Node refuses it: no flag is ever guessed.
pub(super) fn open_flags(
    vm: &VM,
    heap: &mut Heap,
    args: &Args,
    index: usize,
) -> Result<OpenFlags, FsError> {
    if args.len() <= index {
        return Ok(OpenFlags::READ);
    }
    if let Some(flags) = text(heap, args, index) {
        return parse_flags(&flags);
    }
    if let Some(bits) = number(heap, args, index) {
        return bits_flags(bits);
    }
    // null and undefined name no flag: `r` is Node's default
    let named = args.get_handle(heap, index).as_tagged(heap).raw();
    let unnamed = [
        vm.known().undefined.get(heap).raw(),
        vm.known().null.get(heap).raw(),
    ];
    if unnamed.contains(&named) {
        return Ok(OpenFlags::READ);
    }
    Err(invalid_flags(&shown(vm, heap, named)))
}

/// What a flag argument that is neither a string nor a number shows of
/// itself in the message.
fn shown(vm: &VM, heap: &Heap, value: Value) -> String {
    if value == vm.known().true_object.get(heap).raw() {
        return TRUE_WRITTEN.to_string();
    }
    if value == vm.known().false_object.get(heap).raw() {
        return FALSE_WRITTEN.to_string();
    }
    NEITHER_STRING_NOR_NUMBER.to_string()
}

/// Node's string flags, as Node spells them. Every other string is
/// refused, as Node refuses it: `w+x` and `rx` among them.
pub(super) fn parse_flags(flags: &str) -> Result<OpenFlags, FsError> {
    let parsed = match flags {
        "r" | "rs" | "sr" => OpenFlags::READ,
        "r+" | "rs+" | "sr+" => OpenFlags::READ_WRITE,
        "w" => OpenFlags::WRITE_NEW,
        "wx" | "xw" => OpenFlags::WRITE_NEW.exclusive(),
        "w+" => OpenFlags::READ_WRITE_NEW,
        "wx+" | "xw+" => OpenFlags::READ_WRITE_NEW.exclusive(),
        "a" | "as" | "sa" => OpenFlags::APPEND,
        "ax" | "xa" => OpenFlags::APPEND.exclusive(),
        "a+" | "as+" | "sa+" => OpenFlags::APPEND_READ_WRITE,
        "ax+" | "xa+" => OpenFlags::APPEND_READ_WRITE.exclusive(),
        _ => return Err(invalid_flags(&format!("'{flags}'"))),
    };
    Ok(parsed)
}

/// The numeric `O_*` bits, as flags. A number outside the kernel's
/// range is refused, as Node refuses it.
pub(super) fn bits_flags(bits: i64) -> Result<OpenFlags, FsError> {
    if !FLAG_BITS_RANGE.contains(&bits) {
        return Err(flags_out_of_range(&bits.to_string()));
    }
    Ok(OpenFlags {
        read: bits & i64::from(libc::O_RDWR) != 0 || bits & i64::from(libc::O_WRONLY) == 0,
        write: bits & i64::from(libc::O_WRONLY) != 0 || bits & i64::from(libc::O_RDWR) != 0,
        create: bits & i64::from(libc::O_CREAT) != 0,
        truncate: bits & i64::from(libc::O_TRUNC) != 0,
        append: bits & i64::from(libc::O_APPEND) != 0,
        create_new: bits & i64::from(libc::O_CREAT) != 0 && bits & i64::from(libc::O_EXCL) != 0,
    })
}

/// The flags as `OpenOptions`, with the mode a create makes the file
/// with.
pub(super) fn open_options(flags: &OpenFlags, mode: u32) -> OpenOptions {
    let mut options = OpenOptions::new();
    let opened = options
        .read(flags.read || !flags.write)
        .write(flags.write)
        .append(flags.append)
        .truncate(flags.truncate && !flags.append)
        .mode(mode);
    if flags.create_new {
        let _set = opened.create_new(true);
    } else {
        let _set = opened.create(flags.create);
    }
    options
}
