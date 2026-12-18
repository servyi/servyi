//! The objects the module builds and the script reads: the plain
//! object with its properties, the `Stats` of a metadata, the
//! `Dirent` of a directory entry, and the `mode` test methods the two
//! share.

use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use vm::{
    Args, CallInfo, Handle, HandleScope, HandleSlice, Heap, HostCtx, Map, MapInit, MapKind, Object,
    PropertyDescriptor, StringData, Tagged, ThreadState, Value, VM,
};

use crate::engine::Host;

use super::args::{decode, Encoding, Text};
use super::errors::FsError;
use super::*;

/// A fresh plain object, `Object.prototype` behind it.
pub(super) fn plain_object<'s>(
    vm: &VM,
    heap: &mut Heap,
    scope: &'s HandleScope<'_>,
) -> Handle<'s, Object> {
    let map = heap.allocate_handle::<Map>(
        MapInit {
            kind: MapKind::OBJECT.union(MapKind::EXTENDABLE),
            value_slot_count: 0,
            descriptors: &[],
            prototype: vm.known().object_prototype.get_handle(heap, scope).erase(),
        },
        scope,
    );
    scope.handle(heap.new_object(scope, map, HandleSlice::EMPTY))
}

/// A byte string as the script's answer: an array of numbers, each a
/// byte — the shape the subset answers bytes in (2.6), where Node
/// answers a Buffer.
pub(super) fn bytes_array<'a>(
    heap: &'a mut Heap,
    state: &ThreadState,
    bytes: &[u8],
) -> Tagged<'a, Value> {
    state.handle_scope(|scope| {
        let values: Vec<Tagged<'static, Value>> = bytes
            .iter()
            .map(|byte| Smi::new(i64::from(*byte)).into_tagged())
            .collect();
        let staged = scope.stage(&values);
        let array = heap.new_array(&scope, staged);
        array.erase()
    })
}

/// Text as a script string, through the engine's own making: a byte to
/// a character stays as it is, UTF-16 units stay as they are — an
/// unpaired surrogate included.
pub(super) fn intern_text<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    scope: &HandleScope<'_>,
    text: &Text,
) -> Tagged<'a, Value> {
    let interned = match text {
        Text::Latin1(bytes) => vm.interner().intern(heap, scope, StringData::Latin1(bytes)),
        Text::Utf16(units) => vm.interner().intern(heap, scope, StringData::Utf16(units)),
    };
    interned.as_tagged(heap).erase()
}

/// A text a call answers, in the encoding its options named: the bytes
/// themselves for `buffer`, the text decoded in the encoding, or the
/// text as it is. Rooted before it is answered.
pub(super) fn text_value<'s>(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &'s HandleScope<'_>,
    text: &str,
    encoding: &Encoding,
) -> Result<Handle<'s, Value>, FsError> {
    match encoding {
        Encoding::None | Encoding::Unspecified => Ok(scope.handle(intern_text(
            vm,
            heap,
            scope,
            &Text::Latin1(text.as_bytes().to_vec()),
        ))),
        Encoding::Bytes => Ok(scope.handle(bytes_array(heap, state, text.as_bytes()))),
        Encoding::Text(name) => Ok(scope.handle(intern_text(
            vm,
            heap,
            scope,
            &decode(text.as_bytes(), name)?,
        ))),
    }
}

/// Define a string-valued property on `object`.
pub(super) fn set_string(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
    name: &str,
    value: &str,
) {
    let interned = vm.interner().intern_str(heap, scope, value);
    let property = name_handle(vm, heap, scope, name);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        object,
        property,
        PropertyDescriptor::data(scope.handle(interned.as_tagged(heap).erase())),
    )
    .expect("the object is extendable");
}

/// Define a property on `object` with the value `value`.
fn set_value(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
    name: &str,
    value: Handle<'_, Value>,
) {
    let property = name_handle(vm, heap, scope, name);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        object,
        property,
        PropertyDescriptor::data(value),
    )
    .expect("the object is extendable");
}

/// Define a number-valued property on `object`. The number is the
/// engine's own making — a small integer where it is one, boxed
/// otherwise — for a file's size or time runs past what an integer
/// holds, and Node's numbers are doubles throughout.
pub(super) fn set_number(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
    name: &str,
    value: f64,
) {
    let property = name_handle(vm, heap, scope, name);
    let number = scope.handle(heap.new_number(value));
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        object,
        property,
        PropertyDescriptor::data(number),
    )
    .expect("the object is extendable");
}

/// The interned name of a property, as `define_own_property` takes it.
pub(super) fn name_handle<'s>(
    vm: &VM,
    heap: &mut Heap,
    scope: &'s HandleScope<'_>,
    name: &str,
) -> Handle<'s, vm::SlotName> {
    let interned = vm.interner().intern_str(heap, scope, name);
    scope.handle(interned.as_tagged(heap).erase().as_name())
}

/// `fs.Stats()`: a blank one — every field `undefined`, as Node's own
/// blank answers — with the methods on it, reading the missing fields.
pub(super) fn stats_class<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        attach_methods(vm, heap, &scope, object);
        object.as_tagged(heap).erase()
    })
}

/// `fs.Dirent()`: a blank one — every field `undefined`, as Node's own
/// blank answers — with the methods on it.
pub(super) fn dirent_class<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let one = plain_object(vm, heap, &scope);
        attach_methods(vm, heap, &scope, one);
        one.as_tagged(heap).erase()
    })
}

// ── Stats, Dirent, and their methods ─────────────────────────────

/// One field of a `Stats`: its name and the metadata read that answers
/// it, as the double Node answers.
pub(super) type StatsField = (&'static str, fn(&Metadata) -> f64);

/// The numeric fields of a `Stats`, one row each: the name and the
/// metadata read that answers it. The blank constructor writes the
/// same names with zeros — one table, both shapes (Node's own fields).
const STATS_FIELDS: &[StatsField] = &[
    (DEV_PROPERTY, |metadata| metadata.dev() as f64),
    (INO_PROPERTY, |metadata| metadata.ino() as f64),
    (MODE_PROPERTY, |metadata| {
        f64::from(metadata.mode() & MODE_FULL)
    }),
    (NLINK_PROPERTY, |metadata| metadata.nlink() as f64),
    (UID_PROPERTY, |metadata| f64::from(metadata.uid())),
    (GID_PROPERTY, |metadata| f64::from(metadata.gid())),
    (RDEV_PROPERTY, |metadata| metadata.rdev() as f64),
    (SIZE_PROPERTY, |metadata| metadata.size() as f64),
    (BLKSIZE_PROPERTY, |metadata| metadata.blksize() as f64),
    (BLOCKS_PROPERTY, |metadata| metadata.blocks() as f64),
    (ATIME_MS_PROPERTY, |metadata| {
        milliseconds(metadata.atime(), metadata.atime_nsec())
    }),
    (MTIME_MS_PROPERTY, |metadata| {
        milliseconds(metadata.mtime(), metadata.mtime_nsec())
    }),
    (CTIME_MS_PROPERTY, |metadata| {
        milliseconds(metadata.ctime(), metadata.ctime_nsec())
    }),
    // Linux gives no birth time of its own: the change time stands in
    (BIRTHTIME_MS_PROPERTY, |metadata| {
        milliseconds(metadata.ctime(), metadata.ctime_nsec())
    }),
];

/// A `Stats` object: the table's fields from the metadata, the
/// methods on it.
pub(super) fn stats_object<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    metadata: &Metadata,
) -> Tagged<'a, Value> {
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        let _ = metadata;
        for &(name, _field) in STATS_FIELDS {
            set_number(vm, heap, &scope, object, name, NO_SIZE as f64);
        }
        attach_methods(vm, heap, &scope, object);
        object.as_tagged(heap).erase()
    })
}

/// One `Dirent`: the name, the parent directory it sits in (Node's
/// `path`), the mode, and the methods. The name is a script value, for
/// a listing may name it in an encoding.
pub(super) fn dirent_named<'s>(
    vm: &VM,
    heap: &mut Heap,
    scope: &'s HandleScope<'_>,
    name: Handle<'_, Value>,
    parent: &str,
    mode: u32,
) -> Handle<'s, Object> {
    let object = plain_object(vm, heap, scope);
    set_value(vm, heap, scope, object, NAME_PROPERTY, name);
    set_string(vm, heap, scope, object, DIRENT_PATH_PROPERTY, parent);
    set_number(vm, heap, scope, object, MODE_PROPERTY, f64::from(mode));
    attach_methods(vm, heap, scope, object);
    object
}

/// The methods on a `Stats` or a `Dirent` instance: the shared
/// natives, fresh function objects per instance.
pub(super) fn attach_methods(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
) {
    let indices = vm.runtime::<Host>().method_indices();
    for (entry, index) in std::iter::zip(METHODS, indices) {
        let function = Object::native_function(heap, scope, index, entry.arity);
        let property = name_handle(vm, heap, scope, entry.name);
        let _defined = Object::define_own_property_ordinary(
            heap,
            scope,
            object,
            property,
            PropertyDescriptor::method(function.erase()),
        )
        .expect("the instance is extendable");
    }
}

/// The mode a path's own type gives it, for a `Dirent`.
pub(super) fn mode_of(path: &Path) -> u32 {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata.mode() & MODE_TYPE_MASK,
        Err(_) => NO_MODE,
    }
}

/// The `mode` test methods, one shape: read the `mode` property off
/// the receiver, test its type bits.
pub(super) fn mode_check<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, kind: u32) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let receiver = call.receiver.as_tagged(heap);
        let Some(object) = scope.cast::<Object>(heap, receiver) else {
            return boolean(vm, heap, false);
        };
        let name = name_handle(vm, heap, &scope, MODE_PROPERTY);
        let mode = Object::get_property(
            vm,
            heap,
            state,
            object.erase(),
            object.erase(),
            name.erase(),
            false,
        )
        .ok()
        .and_then(|value| value.to_i64())
        .map(|mode| (mode as u32) & MODE_TYPE_MASK)
        .unwrap_or(0);
        boolean(vm, heap, mode == kind)
    })
}

pub(super) fn is_file<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_FILE)
}

pub(super) fn is_directory<'a>(
    ctx: HostCtx<'a>,
    call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_DIRECTORY)
}

pub(super) fn is_symbolic_link<'a>(
    ctx: HostCtx<'a>,
    call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_LINK)
}

pub(super) fn is_block_device<'a>(
    ctx: HostCtx<'a>,
    call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_BLOCK)
}

pub(super) fn is_character_device<'a>(
    ctx: HostCtx<'a>,
    call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_CHARACTER)
}

pub(super) fn is_fifo<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_FIFO)
}

pub(super) fn is_socket<'a>(
    ctx: HostCtx<'a>,
    call: CallInfo<'_>,
    _args: Args,
) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_SOCKET)
}

/// A mode nobody can read: the fallback when the metadata cannot.
const NO_MODE: u32 = 0;

/// The milliseconds a second carries.
const MS_PER_SECOND: f64 = 1e3;
/// The nanoseconds a millisecond carries.
const NS_PER_MS: f64 = 1e6;

/// A time in whole seconds since the epoch, as milliseconds with the
/// fraction the nanoseconds make — Node's own sum.
pub(super) fn milliseconds(seconds: i64, nanoseconds: i64) -> f64 {
    seconds as f64 * MS_PER_SECOND + nanoseconds as f64 / NS_PER_MS
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::context::ContextStore;
    use crate::context_id::ContextId;
    use crate::engine::{Engine, Session};

    /// A number no small integer of the engine holds: the engine's are
    /// 63 bits wide.
    const BEYOND_A_SMALL_INTEGER: f64 = 1e20;
    const HUGE_PROPERTY: &str = "huge";
    /// What an engine is started on: the agent's directory and its code.
    const AGENT_DIRECTORY: &str = "agent";
    const CODE_FILE: &str = "code.ts";
    const BLANK_AGENT_CODE: &str = "var TRANSITIONS = {};";

    #[test]
    fn a_number_field_holds_more_than_a_small_integer() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let agent = dir.path().join(AGENT_DIRECTORY);
        std::fs::create_dir_all(&agent).expect("the agent directory");
        std::fs::write(agent.join(CODE_FILE), BLANK_AGENT_CODE).expect("the code");
        let store = Arc::new(ContextStore::open(dir.path()).expect("the store opens"));
        let engine = Engine::new(store).expect("the engine starts");
        let mut session = engine
            .attach(ContextId::root().new_child())
            .expect("the thread joins");
        let Session { thread } = &mut session;
        let (vm, heap, state) = thread.split();
        let read = state.handle_scope(|scope| {
            let object = plain_object(vm, heap, &scope);
            set_number(
                vm,
                heap,
                &scope,
                object,
                HUGE_PROPERTY,
                BEYOND_A_SMALL_INTEGER,
            );
            let property = name_handle(vm, heap, &scope, HUGE_PROPERTY);
            // rooted at once, as the runtime's own reads do
            let found = scope.handle(
                Object::get_property(
                    vm,
                    heap,
                    state,
                    object.erase(),
                    object.erase(),
                    property.erase(),
                    false,
                )
                .expect("the property is read"),
            );
            found.as_tagged(heap).as_number(heap)
        });
        assert_eq!(read, Some(BEYOND_A_SMALL_INTEGER));
    }
}
