// The host's part of a thread's script (docs/design.md, 3).
//
// The host never reads what a function returns. It calls one of the
// functions below and then reads the global __host by name. Nothing here
// throws: what went wrong is written to __host.kind.
//
// Written for the subset the engine accepts (docs/design.md, M7): single
// quotes, no template literals, no method on a string.

globalThis.__host = { kind: '', prompt: '', error: '', text: '', report: '' };

// How a value is shown in a report (2.8).
globalThis.__show = function (v) {
    if (v === undefined) return 'undefined';
    if (typeof v === 'function') return '<function>';
    if (typeof v === 'number' && isNaN(v)) return 'NaN';
    return JSON.stringify(v);
};

// Whether an object is plain data: made by a literal or by JSON.parse.
globalThis.__plain = function (o) {
    var proto = Object.getPrototypeOf(o);
    return proto === Object.prototype || proto === null;
};

// The first place where a and b differ, as a path into the object; null
// when they are equal.
globalThis.__firstDiff = function (a, b, path) {
    if (a === b) return null;
    if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) {
        return path + ': in original object ' + __show(a) + ' in restored object ' + __show(b);
    }
    if (Array.isArray(a) !== Array.isArray(b)) {
        return path + ': in original object ' + __show(a) + ' in restored object ' + __show(b);
    }
    if (Array.isArray(a)) {
        for (var i = 0; i < a.length; i++) {
            var inArray = __firstDiff(a[i], b[i], path + '[' + i + ']');
            if (inArray !== null) return inArray;
        }
        if (a.length !== b.length) {
            return path + ': in original object length ' + a.length + ' in restored object length ' + b.length;
        }
        return null;
    }
    if (!__plain(a) || !__plain(b)) {
        return path + ': in original object an object that is not plain data in restored object ' + __show(b);
    }
    for (var k in a) {
        var keyPath = path + '.' + k;
        if (!(k in b)) {
            return keyPath + ': in original object ' + __show(a[k]) + ' in restored object <missing>';
        }
        var atKey = __firstDiff(a[k], b[k], keyPath);
        if (atKey !== null) return atKey;
    }
    for (var extra in b) {
        if (!(extra in a)) {
            return path + '.' + extra + ': in original object <missing> in restored object ' + __show(b[extra]);
        }
    }
    return null;
};

// One transition (2.2): look the function up by name — every time (I9) —
// and call it with the state.
//
// An outcome that is a pair [prompt, state] asks the LLM and says which
// state to continue from; anything else is the thread's Result.
globalThis.__run = function (s) {
    var h = globalThis.__host;
    h.kind = '';
    h.prompt = '';
    h.error = '';
    try {
        var name = s.next_transition;
        var step = TRANSITIONS[name];
        if (typeof step !== 'function') {
            h.kind = 'missing';
            h.error = 'The state names the transition ' + __show(name) + ', and TRANSITIONS has no such function.';
            return;
        }
        var outcome = step(s);
        if (Array.isArray(outcome) && outcome.length === 2) {
            if (typeof outcome[0] !== 'string') {
                h.kind = 'thrown';
                h.error = 'The transition returned a prompt that is not a string: ' + __show(outcome[0]);
                return;
            }
            h.kind = 'ask';
            h.prompt = outcome[0];
            globalThis.state = outcome[1];
            return;
        }
        h.kind = 'result';
        h.text = JSON.stringify(outcome === undefined ? null : outcome);
    } catch (e) {
        h.kind = 'thrown';
        h.error = 'The transition threw: ' + (e && e.message ? e.message : __show(e));
    }
};

// The round trip of the state (2.8). __host.text is what gets stored;
// __host.report names the first mismatch, or is empty when there is none.
globalThis.__check = function () {
    var h = globalThis.__host;
    try {
        var text = JSON.stringify(globalThis.state);
        if (typeof text !== 'string') {
            h.text = '';
            h.report = '.: in original object ' + __show(globalThis.state) + ' in restored object <missing>';
            return;
        }
        h.text = text;
        h.report = __firstDiff(globalThis.state, JSON.parse(text), '') || '';
    } catch (e) {
        h.text = '';
        h.report = 'The state could not be stored: ' + (e && e.message ? e.message : __show(e));
    }
};
