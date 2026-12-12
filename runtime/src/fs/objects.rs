//! The objects the module builds and the script reads: the plain
//! object with its properties, the `Stats` of a metadata, the
//! `Dirent` of a directory entry, and the `mode` test methods the two
//! share.

use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use vm::{
    Args, CallInfo, Handle, HandleScope, HandleSlice, Heap, HostCtx, Map, MapInit, MapKind, Object,
    PropertyDescriptor, Tagged, ThreadState, Value, VM,
};

use crate::engine::Host;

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

/// Define a number-valued property on `object`.
pub(super) fn set_number(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
    name: &str,
    value: i64,
) {
    let property = name_handle(vm, heap, scope, name);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        object,
        property,
        PropertyDescriptor::data(scope.handle(Smi::new(value).into_tagged())),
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
/// it.
pub(super) type StatsField = (&'static str, fn(&Metadata) -> i64);

/// The numeric fields of a `Stats`, one row each: the name and the
/// metadata read that answers it. The blank constructor writes the
/// same names with zeros — one table, both shapes (Node's own fields).
const STATS_FIELDS: &[StatsField] = &[
    (DEV_PROPERTY, |metadata| metadata.dev() as i64),
    (INO_PROPERTY, |metadata| metadata.ino() as i64),
    (MODE_PROPERTY, |metadata| {
        i64::from(metadata.mode() & MODE_FULL)
    }),
    (NLINK_PROPERTY, |metadata| metadata.nlink() as i64),
    (UID_PROPERTY, |metadata| i64::from(metadata.uid())),
    (GID_PROPERTY, |metadata| i64::from(metadata.gid())),
    (RDEV_PROPERTY, |metadata| metadata.rdev() as i64),
    (SIZE_PROPERTY, |metadata| metadata.size() as i64),
    (BLKSIZE_PROPERTY, |metadata| metadata.blksize() as i64),
    (BLOCKS_PROPERTY, |metadata| metadata.blocks() as i64),
    (ATIME_MS_PROPERTY, |metadata| milliseconds(metadata.atime())),
    (MTIME_MS_PROPERTY, |metadata| milliseconds(metadata.mtime())),
    (CTIME_MS_PROPERTY, |metadata| milliseconds(metadata.ctime())),
    // Linux gives no birth time of its own: the change time stands in
    (BIRTHTIME_MS_PROPERTY, |metadata| {
        milliseconds(metadata.ctime())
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
        for &(name, field) in STATS_FIELDS {
            set_number(vm, heap, &scope, object, name, field(metadata));
        }
        attach_methods(vm, heap, &scope, object);
        object.as_tagged(heap).erase()
    })
}

/// One `Dirent`: the name, the parent directory it sits in (Node's
/// `path`), the mode, and the methods.
pub(super) fn dirent<'s>(
    vm: &VM,
    heap: &mut Heap,
    scope: &'s HandleScope<'_>,
    name: &str,
    parent: &str,
    mode: u32,
) -> Handle<'s, Object> {
    let object = plain_object(vm, heap, scope);
    set_string(vm, heap, scope, object, NAME_PROPERTY, name);
    set_string(vm, heap, scope, object, DIRENT_PATH_PROPERTY, parent);
    set_number(vm, heap, scope, object, MODE_PROPERTY, i64::from(mode));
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
const MS_PER_SECOND: i64 = 1000;

/// A time in whole seconds since the epoch, as whole milliseconds.
pub(super) fn milliseconds(seconds: i64) -> i64 {
    seconds.saturating_mul(MS_PER_SECOND)
}
