//! The script's values as Node reads them when it checks an argument:
//! the kind of a value, how Node shows one in a message, and how it
//! names what it received. Every error the file calls answer to an
//! argument they cannot take is built from these (`errors.rs`), so that
//! it reads as Node's does.

use vm::{
    Convert, Float, Handle, HandleScope, Heap, Hint, MapKind, Object, StringRef, Symbol, Tagged,
    ThreadState, Value, VM,
};

use super::objects::name_handle;

/// The kind of a script value, as `typeof`, the arrays and the dates
/// tell it apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Undefined,
    Null,
    Boolean,
    Number,
    String,
    Symbol,
    Function,
    Array,
    Date,
    Object,
}

/// How far a message looks into an array or an object.
const SHOWN_DEPTH: usize = 2;
/// The characters a separated number's separators are put between.
const DIGIT_GROUP: usize = 3;
const GROUP_SEPARATOR: char = '_';
/// The numbers Node's range messages separate: those beyond what an
/// unsigned int holds and one more.
const SEPARATED_ABOVE: f64 = u32::MAX as f64 + ONE_MORE;
/// The first group of three needs no separator before it.
const ONE_MORE: f64 = 1.0;
const FIRST_GROUP: usize = 0;
/// No characters before the first full group.
const NO_LEADING: usize = 0;
/// The width of a minus sign.
const SIGN_WIDTH: usize = 1;
const MINUS: char = '-';
/// The same, as the byte a number's text carries.
const MINUS_BYTE: u8 = b'-';
/// What separates an item from the one before it.
const SPACE: char = ' ';
const SINGLE_QUOTE: char = '\'';
const DOUBLE_QUOTE: char = '"';
const BACKSLASH: char = '\\';
const LINE_FEED: char = '\n';
const CARRIAGE_RETURN: char = '\r';
const TAB: char = '\t';
const ESCAPED_BACKSLASH: &str = "\\\\";
const ESCAPED_LINE_FEED: &str = "\\n";
const ESCAPED_CARRIAGE_RETURN: &str = "\\r";
const ESCAPED_TAB: &str = "\\t";
/// What a function is called, and what it is called after.
const SHOWN_NAMELESS_FUNCTION: &str = "[Function (anonymous)]";
const FUNCTION_NAMED: &str = "[Function: ";
const SHOWN_OBJECT: &str = "[Object]";
const SHOWN_ARRAY: &str = "[Array]";
const NAME_PROPERTY: &str = "name";
const CONSTRUCTOR_PROPERTY: &str = "constructor";
const LENGTH_PROPERTY: &str = "length";
const PLAIN_OBJECT: &str = "Object";
/// How the kinds are named after "an instance of" and after "type".
const INSTANCE_ARRAY: &str = "an instance of Array";
const INSTANCE_DATE: &str = "an instance of Date";
const INSTANCE_OF: &str = "an instance of ";
const SHOWN_NUMBER: &str = "type number (";
const SHOWN_STRING: &str = "type string (";
const SHOWN_BOOLEAN: &str = "type boolean (";
const SHOWN_TYPED_SYMBOL: &str = "type symbol (";
const SHOWN_FUNCTION: &str = "function ";
const CLOSE_PARENTHESIS: &str = ")";
const SHOWN_TRUE: &str = "true";
const SHOWN_UNDEFINED: &str = "undefined";
const SHOWN_NULL: &str = "null";
/// A symbol as a message shows it.
const SHOWN_SYMBOL: &str = "Symbol(";
const SHOWN_NO_DESCRIPTION: &str = "Symbol()";
/// A date's slot that holds its time, in milliseconds.
const DATE_TIME_SLOT: usize = 0;
/// How an array or an object is written: `[ 1, 2 ]`, `{ a: 1 }`.
const ARRAY_OPEN: &str = "[ ";
const ARRAY_CLOSE: &str = " ]";
const EMPTY_ARRAY: &str = "[]";
const OBJECT_OPEN: char = '{';
const OBJECT_CLOSE: &str = " }";
const EMPTY_OBJECT: &str = "{}";
const ITEM_SEPARATOR: &str = ", ";
const KEY_VALUE: &str = ": ";
/// The first item of an array or an object has no separator before it.
const FIRST_ITEM: usize = 0;

/// The kind of a value.
pub(super) fn kind(heap: &Heap, value: Tagged<'_, Value>) -> Kind {
    let known = heap.known();
    if value.is_smi() || value.get_as::<Float>(heap).is_some() {
        return Kind::Number;
    }
    if value == known.undefined.get(heap) {
        return Kind::Undefined;
    }
    if value == known.null.get(heap) {
        return Kind::Null;
    }
    if value == known.true_object.get(heap) || value == known.false_object.get(heap) {
        return Kind::Boolean;
    }
    if StringRef::try_from(heap, value).is_some() {
        return Kind::String;
    }
    if value.get_as::<Symbol>(heap).is_some() {
        return Kind::Symbol;
    }
    if value.is_callable(heap) {
        return Kind::Function;
    }
    if let Some(object) = value.as_heap_object() {
        if object.as_ref().is_array_exotic(heap) {
            return Kind::Array;
        }
        if object.as_ref().map(heap).kind().contains(MapKind::DATE) {
            return Kind::Date;
        }
    }
    Kind::Object
}

/// The Rust text of a script string.
pub(super) fn string(heap: &Heap, value: Tagged<'_, Value>) -> Option<String> {
    StringRef::try_from(heap, value).map(|string| string.to_rust_string(heap))
}

/// A script string's UTF-16 units: the engine's own text, which keeps
/// an unpaired surrogate as it is.
pub(super) fn units(heap: &Heap, value: Tagged<'_, Value>) -> Option<Vec<u16>> {
    StringRef::try_from(heap, value).map(|string| string.to_units(heap))
}

/// A value as text, as `'' + value` makes it.
pub(super) fn to_text<'h>(
    vm: &'h VM,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
) -> Option<Tagged<'h, Value>> {
    if !value.as_tagged(heap).is_primitive(heap) {
        let primitive = Object::to_primitive(vm, &mut *heap, state, value, Hint::String).ok()?;
        // rooted before the heap is used again
        let primitive = scope.handle(primitive);
        return Convert::to_string(vm, heap, state, scope, primitive).ok();
    }
    Convert::to_string(vm, heap, state, scope, value).ok()
}

/// The time a date holds, in milliseconds; `None` for anything else.
pub(super) fn date_time(heap: &Heap, value: Tagged<'_, Value>) -> Option<f64> {
    let object = value.as_heap_object()?;
    if !object.as_ref().map(heap).kind().contains(MapKind::DATE) {
        return None;
    }
    object
        .as_ref()
        .slots(heap)
        .at(heap, DATE_TIME_SLOT)
        .as_number(heap)
}

/// A number as JavaScript writes it — and, when `separated`, with the
/// separators Node's range messages put in a number beyond an unsigned
/// int's width: `68_719_476_735`.
pub(super) fn number_text(x: f64, separated: bool) -> String {
    let plain = Convert::number_to_string(x);
    if separated && x.is_finite() && x.abs() > SEPARATED_ABOVE {
        return separate(&plain);
    }
    plain
}

/// `68719476735` as `68_719_476_735` — and `1.5e+21` as `1_.5e_+21`,
/// for Node groups characters, not digits: every third from the right,
/// a minus sign aside.
fn separate(digits: &str) -> String {
    // a leading minus, read as the byte it is
    let negative = digits.as_bytes().first() == Some(&MINUS_BYTE);
    let unsigned = if negative {
        &digits[SIGN_WIDTH..]
    } else {
        digits
    };
    let mut out = String::new();
    if negative {
        out.push(MINUS);
    }
    let leading = unsigned.len() % DIGIT_GROUP;
    out.push_str(&unsigned[..leading]);
    for (place, group) in unsigned.as_bytes()[leading..]
        .chunks(DIGIT_GROUP)
        .enumerate()
    {
        if place > FIRST_GROUP || leading > NO_LEADING {
            out.push(GROUP_SEPARATOR);
        }
        for written in group {
            out.push(char::from(*written));
        }
    }
    out
}

/// A string as Node's messages quote it: in single quotes, or in double
/// quotes when it holds a single quote and no double one; a line break,
/// a tab, a backslash and the quote itself written escaped.
pub(super) fn quoted(text: &str) -> String {
    let quote = if text.contains(SINGLE_QUOTE) && !text.contains(DOUBLE_QUOTE) {
        DOUBLE_QUOTE
    } else {
        SINGLE_QUOTE
    };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            BACKSLASH => out.push_str(ESCAPED_BACKSLASH),
            LINE_FEED => out.push_str(ESCAPED_LINE_FEED),
            CARRIAGE_RETURN => out.push_str(ESCAPED_CARRIAGE_RETURN),
            TAB => out.push_str(ESCAPED_TAB),
            c if c == quote => {
                out.push(BACKSLASH);
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// How Node shows a value in a message — `util.inspect`'s short form:
/// `42`, `'x'`, `true`, `undefined`, `{}`, `[ 1 ]`, `{ flag: 'z' }`,
/// `[Function (anonymous)]`.
pub(super) fn shown(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    value: Handle<'_, Value>,
) -> String {
    state.handle_scope(|scope| show(vm, heap, state, &scope, value, SHOWN_DEPTH))
}

fn show(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
    depth: usize,
) -> String {
    let tagged = value.as_tagged(heap);
    match kind(heap, tagged) {
        Kind::Undefined => SHOWN_UNDEFINED.to_string(),
        Kind::Null => SHOWN_NULL.to_string(),
        Kind::Boolean => shown_boolean(heap, tagged),
        Kind::Number => number_text(tagged.as_number(heap).unwrap_or_default(), false),
        Kind::String => quoted(&string(heap, tagged).unwrap_or_default()),
        Kind::Symbol => shown_symbol(heap, tagged),
        Kind::Function => match name(vm, heap, state, scope, value) {
            Some(name) if !name.is_empty() => {
                format!("{FUNCTION_NAMED}{name}{CLOSE_PARENTHESIS}")
            }
            _ => SHOWN_NAMELESS_FUNCTION.to_string(),
        },
        Kind::Date => shown_date(vm, heap, state, scope, value),
        Kind::Array => shown_array(vm, heap, state, scope, value, depth),
        Kind::Object => shown_object(vm, heap, state, scope, value, depth),
    }
}

fn shown_boolean(heap: &Heap, value: Tagged<'_, Value>) -> String {
    if value == heap.known().true_object.get(heap) {
        SHOWN_TRUE.to_string()
    } else {
        SHOWN_FALSE.to_string()
    }
}

const SHOWN_FALSE: &str = "false";

/// A symbol as a message shows it: `Symbol(s)`, or `Symbol()` for one
/// without a description.
fn shown_symbol(heap: &Heap, value: Tagged<'_, Value>) -> String {
    let description = value
        .get_as::<Symbol>(heap)
        .map(|symbol| symbol.description(heap))
        .and_then(|description| string(heap, description));
    match description {
        Some(description) => format!("{SHOWN_SYMBOL}{description}{CLOSE_PARENTHESIS}"),
        None => SHOWN_NO_DESCRIPTION.to_string(),
    }
}

/// A date as a message shows it: the way the script writes it.
fn shown_date(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
) -> String {
    Convert::to_string(vm, heap, state, scope, value)
        .ok()
        // rooted before the heap is used again
        .map(|text| scope.handle(text))
        .and_then(|text| string(heap, text.as_tagged(heap)))
        .unwrap_or_default()
}

fn shown_array(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
    depth: usize,
) -> String {
    let length = usize::try_from(
        property(vm, heap, state, scope, value, LENGTH_PROPERTY)
            .map(|found| found.as_tagged(heap).to_i64())
            .unwrap_or_default()
            .unwrap_or_default(),
    )
    .unwrap_or(0);
    if depth == 0 {
        return SHOWN_ARRAY.to_string();
    }
    if length == 0 {
        return EMPTY_ARRAY.to_string();
    }
    let mut out = String::from(ARRAY_OPEN);
    for i in 0..length {
        if i > FIRST_ITEM {
            out.push_str(ITEM_SEPARATOR);
        }
        out.push_str(&shown_item(
            vm,
            heap,
            state,
            scope,
            value,
            &i.to_string(),
            depth,
        ));
    }
    out.push_str(ARRAY_CLOSE);
    out
}

fn shown_object(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
    depth: usize,
) -> String {
    if depth == 0 {
        return SHOWN_OBJECT.to_string();
    }
    let keys = own_strings(vm, heap, state, scope, value).unwrap_or_default();
    if keys.is_empty() {
        return EMPTY_OBJECT.to_string();
    }
    let mut out = String::from(OBJECT_OPEN);
    for (place, key) in keys.iter().enumerate() {
        if place > FIRST_ITEM {
            out.push_str(ITEM_SEPARATOR);
        }
        out.push(SPACE);
        out.push_str(key);
        out.push_str(KEY_VALUE);
        out.push_str(&shown_item(vm, heap, state, scope, value, key, depth));
    }
    out.push_str(OBJECT_CLOSE);
    out
}

/// A property's value as it is shown inside an array or an object.
fn shown_item(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
    key: &str,
    depth: usize,
) -> String {
    property(vm, heap, state, scope, value, key)
        .map(|found| show(vm, heap, state, scope, found, depth - 1))
        .unwrap_or_default()
}

/// How Node names a received value after an argument's accepted types:
/// `type number (42)`, `type string ('x')`, `undefined`, `null`,
/// `an instance of Array`, `an instance of Object`, `function name`.
pub(super) fn received(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    value: Handle<'_, Value>,
) -> String {
    state.handle_scope(|scope| match kind(heap, value.as_tagged(heap)) {
        Kind::Undefined => SHOWN_UNDEFINED.to_string(),
        Kind::Null => SHOWN_NULL.to_string(),
        Kind::Boolean => typed(vm, heap, state, &scope, SHOWN_BOOLEAN, value),
        Kind::Number => typed(vm, heap, state, &scope, SHOWN_NUMBER, value),
        Kind::String => typed(vm, heap, state, &scope, SHOWN_STRING, value),
        Kind::Symbol => typed(vm, heap, state, &scope, SHOWN_TYPED_SYMBOL, value),
        Kind::Function => format!(
            "{SHOWN_FUNCTION}{}",
            name(vm, heap, state, &scope, value).unwrap_or_default()
        ),
        Kind::Array => INSTANCE_ARRAY.to_string(),
        Kind::Date => INSTANCE_DATE.to_string(),
        Kind::Object => {
            let named = property(vm, heap, state, &scope, value, CONSTRUCTOR_PROPERTY)
                .and_then(|found| name(vm, heap, state, &scope, found))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| PLAIN_OBJECT.to_string());
            format!("{INSTANCE_OF}{named}")
        }
    })
}

/// A received value as `type number (42)`: its kind, and how it is shown.
fn typed(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    prefix: &str,
    value: Handle<'_, Value>,
) -> String {
    format!(
        "{prefix}{}{CLOSE_PARENTHESIS}",
        show(vm, heap, state, scope, value, SHOWN_DEPTH)
    )
}

/// The value of a function's or a class's `name`.
fn name(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
) -> Option<String> {
    let named = property(vm, heap, state, scope, value, NAME_PROPERTY)?;
    string(heap, named.as_tagged(heap))
}

/// A property of a value, rooted.
fn property<'s>(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &'s HandleScope<'_>,
    value: Handle<'_, Value>,
    key: &str,
) -> Option<Handle<'s, Value>> {
    let holder = scope.cast::<Object>(heap, value.as_tagged(heap))?;
    let key = name_handle(vm, heap, scope, key);
    Object::get_property(
        vm,
        heap,
        state,
        holder.erase(),
        holder.erase(),
        key.erase(),
        false,
    )
    .ok()
    .map(|found| scope.handle(found))
}

/// An object's own property names that are strings.
fn own_strings(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &HandleScope<'_>,
    value: Handle<'_, Value>,
) -> Option<Vec<String>> {
    let holder = scope.cast::<Object>(heap, value.as_tagged(heap))?;
    let keys = Object::own_property_keys(vm, heap, state, scope, holder.erase()).ok()?;
    keys.iter()
        .map(|key| string(heap, key.as_tagged(heap)))
        .collect()
}
