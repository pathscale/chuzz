//! Browser compatibility APIs that can be implemented in the page realm.
//!
//! Native DOM, networking and byte conversion remain owned by the page host.

use std::sync::{Arc, OnceLock};

use blitz_script_ekojit::{EkojitDocument, PageSource};

const LAZY_COMPAT: &[(&str, &str)] = &[
    (
        "compat-bigint",
        r#"(function (g) {
  'use strict';
  if (typeof g.BigInt !== 'function') {
    g.BigInt = (function () {
      'use strict';
      // Compatibility value for constructor-based integer formatting and width
      // conversion. Integer literals and operators remain compiler-controlled.
      function digits(value) {
        if (value && typeof value === 'object' && value._integerDigits) return [value._integerNegative, value._integerDigits.slice()];
        if (typeof value === 'number' && (!isFinite(value) || Math.floor(value) !== value)) throw new RangeError('Invalid integer');
        if (value === true) value = '1';
        if (value === false) value = '0';
        var text = String(value).trim(), negative = false, radix = 10, start = 0;
        if (text[0] === '-' || text[0] === '+') { negative = text[0] === '-'; start = 1; }
        var prefix = text.slice(start, start + 2).toLowerCase();
        if (prefix === '0x' || prefix === '0o' || prefix === '0b') {
          if (start !== 0) throw new SyntaxError('Invalid integer');
          radix = prefix === '0x' ? 16 : prefix === '0o' ? 8 : 2; start += 2;
        }
        if (text.length > 20000) throw new RangeError('Integer size limit');
        if (start === text.length && text.length !== 0) throw new SyntaxError('Invalid integer');
        var result = [0], alphabet = '0123456789abcdefghijklmnopqrstuvwxyz';
        for (var i = start; i < text.length; i++) {
          var digit = alphabet.indexOf(text[i].toLowerCase());
          if (digit < 0 || digit >= radix) throw new SyntaxError('Invalid integer');
          var carry = digit;
          for (var j = 0; j < result.length; j++) { var n = result[j] * radix + carry; result[j] = n % 10; carry = Math.floor(n / 10); }
          while (carry) { result.push(carry % 10); carry = Math.floor(carry / 10); }
        }
        return [negative && !(result.length === 1 && result[0] === 0), result];
      }
      function box(negative, value) {
        var result = Object.create(BigInt.prototype);
        result._integerNegative = negative; result._integerDigits = value; return result;
      }
      function BigInt(value) { var parsed = digits(value); return box(parsed[0], parsed[1]); }
      BigInt.prototype.toString = function (radix) {
        radix = radix === undefined ? 10 : Number(radix);
        if (radix < 2 || radix > 36 || Math.floor(radix) !== radix) throw new RangeError('Invalid radix');
        var value = this._integerDigits.slice(), out = '', alphabet = '0123456789abcdefghijklmnopqrstuvwxyz';
        do {
          var carry = 0;
          for (var i = value.length - 1; i >= 0; i--) { var n = carry * 10 + value[i]; value[i] = Math.floor(n / radix); carry = n % radix; }
          out = alphabet[carry] + out;
          while (value.length > 1 && value[value.length - 1] === 0) value.pop();
        } while (value.length > 1 || value[0] !== 0);
        return (this._integerNegative ? '-' : '') + out;
      };
      BigInt.prototype.valueOf = function () { return Number(this.toString()); };
      function width(bits, value, signed) {
        bits = Number(bits);
        if (!isFinite(bits) || bits < 0 || Math.floor(bits) !== bits || bits > 65536) throw new RangeError('Invalid integer width');
        var parsed = BigInt(value), binary = parsed.toString(2), negative = binary[0] === '-';
        if (negative) binary = binary.slice(1);
        var low = binary.slice(Math.max(0, binary.length - bits));
        while (low.length < bits) low = '0' + low;
        if (bits === 0) return BigInt(0);
        if (negative) {
          var out = '', carry = 1;
          for (var i = low.length - 1; i >= 0; i--) { var digit = (low[i] === '0' ? 1 : 0) + carry; out = String(digit % 2) + out; carry = Math.floor(digit / 2); }
          low = out;
        }
        var result = BigInt('0b' + low);
        if (signed && low[0] === '1') {
          var complement = '', carry = 1;
          for (var i = low.length - 1; i >= 0; i--) { var digit = (low[i] === '0' ? 1 : 0) + carry; complement = String(digit % 2) + complement; carry = Math.floor(digit / 2); }
          result = BigInt('0b' + complement); result._integerNegative = true;
        }
        return result;
      }
      BigInt.asUintN = function (bits, value) { return width(bits, value, false); };
      BigInt.asIntN = function (bits, value) { return width(bits, value, true); };
      return BigInt;
    })();
  }
})(globalThis);"#,
    ),
    (
        "compat-es-fallback",
        r#"(function (g) {
  'use strict';
  if (typeof g.Error === 'undefined') {
    function Error(message) {
      var error = Object.create(Error.prototype);
      error.message = message === undefined ? '' : String(message);
      return error;
    }
    Error.prototype.name = 'Error';
    Error.prototype.message = '';
    Error.prototype.toString = function () {
      var name = this.name === undefined ? 'Error' : String(this.name);
      var message = this.message === undefined ? '' : String(this.message);
      return name === '' ? message : message === '' ? name : name + ': ' + message;
    };
    g.Error = Error;
    function errorType(name) {
      function NamedError(message) {
        var error = Object.create(NamedError.prototype);
        error.message = message === undefined ? '' : String(message);
        return error;
      }
      NamedError.prototype = Object.create(Error.prototype);
      NamedError.prototype.name = name;
      NamedError.prototype.constructor = NamedError;
      return NamedError;
    }
    g.TypeError = errorType('TypeError');
    g.RangeError = errorType('RangeError');
    g.ReferenceError = errorType('ReferenceError');
    g.SyntaxError = errorType('SyntaxError');
    g.EvalError = errorType('EvalError');
    g.URIError = errorType('URIError');
  }

  function namedError(name, message) {
    var error = new g.Error(message || name);
    error.name = name;
    return error;
  }

  if (typeof g.encodeURIComponent !== 'function' || typeof g.encodeURI !== 'function') {
    function uriEncode(value, component) {
      var input = String(value), result = '', hex = '0123456789ABCDEF';
      var safe = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()" + (component ? '' : ';/?:@&=+$,#');
      function byte(n) { result += '%' + hex[(n >> 4) & 15] + hex[n & 15]; }
      for (var i = 0; i < input.length; i++) {
        var c = input.charCodeAt(i);
        if (c < 128 && safe.indexOf(input[i]) >= 0) { result += input[i]; continue; }
        if (c >= 0xD800 && c <= 0xDBFF) {
          var low = input.charCodeAt(++i);
          if (!(low >= 0xDC00 && low <= 0xDFFF)) throw namedError('URIError', 'Malformed URI');
          c = 0x10000 + (c - 0xD800) * 1024 + low - 0xDC00;
        } else if (c >= 0xDC00 && c <= 0xDFFF) throw namedError('URIError', 'Malformed URI');
        if (c < 128) byte(c);
        else if (c < 2048) { byte(192 | (c >> 6)); byte(128 | (c & 63)); }
        else if (c < 65536) { byte(224 | (c >> 12)); byte(128 | ((c >> 6) & 63)); byte(128 | (c & 63)); }
        else { byte(240 | (c >> 18)); byte(128 | ((c >> 12) & 63)); byte(128 | ((c >> 6) & 63)); byte(128 | (c & 63)); }
      }
      return result;
    }
    if (typeof g.encodeURIComponent !== 'function') g.encodeURIComponent = function (v) { return uriEncode(v, true); };
    if (typeof g.encodeURI !== 'function') g.encodeURI = function (v) { return uriEncode(v, false); };
  }
  if (typeof g.decodeURIComponent !== 'function' || typeof g.decodeURI !== 'function') {
    function uriDecode(value, component) {
      var input = String(value), result = '', reserved = ';/?:@&=+$,#';
      function byte(index) {
        if (input[index] !== '%' || index + 2 >= input.length) throw namedError('URIError', 'Malformed URI');
        var a = '0123456789abcdef'.indexOf(input[index + 1].toLowerCase());
        var b = '0123456789abcdef'.indexOf(input[index + 2].toLowerCase());
        if (a < 0 || b < 0) throw namedError('URIError', 'Malformed URI');
        return a * 16 + b;
      }
      for (var i = 0; i < input.length; i++) {
        if (input[i] !== '%') { result += input[i]; continue; }
        var start = i, first = byte(i), count = first < 128 ? 1 : first >= 194 && first <= 223 ? 2 : first >= 224 && first <= 239 ? 3 : first >= 240 && first <= 244 ? 4 : 0;
        if (!count) throw namedError('URIError', 'Malformed URI');
        var point = first & (count === 1 ? 127 : count === 2 ? 31 : count === 3 ? 15 : 7);
        for (var j = 1; j < count; j++) { i += 3; var next = byte(i); if (next < 128 || next > 191) throw namedError('URIError', 'Malformed URI'); point = point * 64 + next - 128; }
        i += 2;
        if ((count === 2 && point < 128) || (count === 3 && point < 2048) || (count === 4 && point < 65536) || point > 0x10FFFF || (point >= 0xD800 && point <= 0xDFFF)) throw namedError('URIError', 'Malformed URI');
        if (!component && point < 128 && reserved.indexOf(String.fromCharCode(point)) >= 0) result += input.slice(start, i + 1);
        else if (point < 65536) result += String.fromCharCode(point);
        else { point -= 65536; result += String.fromCharCode(0xD800 + (point >> 10), 0xDC00 + (point & 1023)); }
      }
      return result;
    }
    if (typeof g.decodeURIComponent !== 'function') g.decodeURIComponent = function (v) { return uriDecode(v, true); };
    if (typeof g.decodeURI !== 'function') g.decodeURI = function (v) { return uriDecode(v, false); };
  }

  if (typeof Number.isSafeInteger !== 'function') {
    Number.isSafeInteger = function (value) {
      return Number.isInteger(value) && Math.abs(value) <= 9007199254740991;
    };
  }

  if (typeof g.AggregateError === 'undefined') {
    function AggregateError(errors, message) {
      var error = new g.Error(message === undefined ? '' : String(message));
      error.name = 'AggregateError';
      error.errors = Array.isArray(errors) ? errors.slice() : Array.from(errors || []);
      return error;
    }
    AggregateError.prototype = Object.create(g.Error.prototype);
    AggregateError.prototype.name = 'AggregateError';
    AggregateError.prototype.constructor = AggregateError;
    g.AggregateError = AggregateError;
  }

  if (typeof g.Promise === 'function') {
    if (typeof g.Promise.all !== 'function') {
      g.Promise.all = function (iterable) {
        return new g.Promise(function (resolve, reject) {
          var items = Array.isArray(iterable) ? iterable : Array.from(iterable);
          var total = items.length;
          if (total === 0) { resolve([]); return; }
          var results = new Array(total);
          var remaining = total;
          for (var i = 0; i < total; i++) {
            (function (index, item) {
              g.Promise.resolve(item).then(function (value) {
                results[index] = value;
                remaining -= 1;
                if (remaining === 0) { resolve(results); }
              }, reject);
            })(i, items[i]);
          }
        });
      };
    }
    if (typeof g.Promise.allSettled !== 'function') {
      g.Promise.allSettled = function (iterable) {
        return new g.Promise(function (resolve) {
          var items = Array.isArray(iterable) ? iterable : Array.from(iterable);
          var total = items.length;
          if (total === 0) { resolve([]); return; }
          var results = new Array(total);
          var remaining = total;
          for (var i = 0; i < total; i++) {
            (function (index, item) {
              g.Promise.resolve(item).then(function (value) {
                results[index] = { status: 'fulfilled', value: value };
                remaining -= 1;
                if (remaining === 0) { resolve(results); }
              }, function (reason) {
                results[index] = { status: 'rejected', reason: reason };
                remaining -= 1;
                if (remaining === 0) { resolve(results); }
              });
            })(i, items[i]);
          }
        });
      };
    }
    if (typeof g.Promise.race !== 'function') {
      g.Promise.race = function (iterable) {
        return new g.Promise(function (resolve, reject) {
          var items = Array.isArray(iterable) ? iterable : Array.from(iterable);
          for (var i = 0; i < items.length; i++) {
            g.Promise.resolve(items[i]).then(resolve, reject);
          }
        });
      };
    }
    if (typeof g.Promise.any !== 'function') {
      g.Promise.any = function (iterable) {
        return new g.Promise(function (resolve, reject) {
          var items = Array.isArray(iterable) ? iterable : Array.from(iterable);
          var total = items.length;
          if (total === 0) { reject(new g.AggregateError([], 'All promises were rejected')); return; }
          var errors = new Array(total);
          var remaining = total;
          for (var i = 0; i < total; i++) {
            (function (index, item) {
              g.Promise.resolve(item).then(resolve, function (reason) {
                errors[index] = reason;
                remaining -= 1;
                if (remaining === 0) { reject(new g.AggregateError(errors, 'All promises were rejected')); }
              });
            })(i, items[i]);
          }
        });
      };
    }
  }

  if (typeof g.Date === "function") {
    if (typeof g.Date.now !== "function") g.Date.now = function now() { return 1700000000000; };
    if (typeof g.Date.parse !== "function") g.Date.parse = function parse(s) { return 1700000000000; };
    if (typeof g.Date.UTC !== "function") g.Date.UTC = function UTC(y, m, d, h, min, s, ms) { return 1700000000000; };
    if (g.Date.prototype) {
      if (typeof g.Date.prototype.toLocaleDateString !== "function") g.Date.prototype.toLocaleDateString = function toLocaleDateString() { return "11/14/2023"; };
      if (typeof g.Date.prototype.toLocaleTimeString !== "function") g.Date.prototype.toLocaleTimeString = function toLocaleTimeString() { return "10:13:20 PM"; };
      if (typeof g.Date.prototype.toLocaleString !== "function") g.Date.prototype.toLocaleString = function toLocaleString() { return "11/14/2023, 10:13:20 PM"; };
      if (typeof g.Date.prototype.toDateString !== "function") g.Date.prototype.toDateString = function toDateString() { return "Tue Nov 14 2023"; };
      if (typeof g.Date.prototype.toTimeString !== "function") g.Date.prototype.toTimeString = function toTimeString() { return "22:13:20 GMT+0000 (UTC)"; };
      if (typeof g.Date.prototype.toUTCString !== "function") g.Date.prototype.toUTCString = function toUTCString() { return "Tue, 14 Nov 2023 22:13:20 GMT"; };
      if (typeof g.Date.prototype.getFullYear !== "function") g.Date.prototype.getFullYear = function getFullYear() { return 2023; };
      if (typeof g.Date.prototype.getMonth !== "function") g.Date.prototype.getMonth = function getMonth() { return 10; };
      if (typeof g.Date.prototype.getDate !== "function") g.Date.prototype.getDate = function getDate() { return 14; };
      if (typeof g.Date.prototype.getDay !== "function") g.Date.prototype.getDay = function getDay() { return 2; };
      if (typeof g.Date.prototype.getHours !== "function") g.Date.prototype.getHours = function getHours() { return 22; };
      if (typeof g.Date.prototype.getMinutes !== "function") g.Date.prototype.getMinutes = function getMinutes() { return 13; };
      if (typeof g.Date.prototype.getSeconds !== "function") g.Date.prototype.getSeconds = function getSeconds() { return 20; };
      if (typeof g.Date.prototype.getMilliseconds !== "function") g.Date.prototype.getMilliseconds = function getMilliseconds() { return 0; };
      if (typeof g.Date.prototype.getTimezoneOffset !== "function") g.Date.prototype.getTimezoneOffset = function getTimezoneOffset() { return 0; };
    }
  }
  if (typeof String.prototype.repeat !== "function") {
    String.prototype.repeat = function repeat(count) {
      var text = String(this), size = Math.floor(Number(count));
      if (!isFinite(size) || size < 0) throw new RangeError("Invalid count value");
      if (size && text.length > 0x1fffffff / size) throw new RangeError("Invalid string length");
      var result = "";
      while (size > 0) { if (size % 2 === 1) result += text; size = Math.floor(size / 2); if (size) text += text; }
      return result;
    };
  }
  if (typeof String.prototype.padEnd !== "function") {
    String.prototype.padEnd = function padEnd(targetLength, fillString) {
      var text = String(this), length = Math.floor(Number(targetLength)) || 0;
      if (length <= text.length) return text;
      var fill = fillString === undefined ? " " : String(fillString);
      if (!fill) return text;
      while (text.length < length) text += fill.slice(0, length - text.length);
      return text;
    };
  }
  if (typeof String.prototype.padStart !== "function") {
    String.prototype.padStart = function padStart(targetLength, fillString) {
      var text = String(this), length = Math.floor(Number(targetLength)) || 0;
      if (length <= text.length) return text;
      var fill = fillString === undefined ? " " : String(fillString);
      if (!fill) return text;
      while (text.length < length) text = fill.slice(0, length - text.length) + text;
      return text;
    };
  }
  if (typeof String.prototype.trimStart !== "function") {
    String.prototype.trimStart = function trimStart() { return String(this).replace(/^\s+/, ""); };
  }
  if (typeof String.prototype.trimEnd !== "function") {
    String.prototype.trimEnd = function trimEnd() { return String(this).replace(/\s+$/, ""); };
  }
  if (typeof String.prototype.charAt === "undefined") {
    String.prototype.charAt = function (position) {
      var text = String(this), index = Number(position) || 0;
      index = index < 0 ? Math.ceil(index) : Math.floor(index);
      return index < 0 || index >= text.length ? "" : text.slice(index, index + 1);
    };
  }
  if (typeof String.prototype.substr === 'undefined') {
    String.prototype.substr = function (start, length) {
      var text = String(this), size = text.length;
      var first = Number(start) || 0;
      first = first < 0 ? Math.max(size + Math.ceil(first), 0) : Math.min(Math.floor(first), size);
      var count = arguments.length < 2 ? size : Math.max(Number(length) || 0, 0);
      return text.substring(first, Math.min(first + Math.floor(count), size));
    };
  }
  if (typeof g.atob === 'undefined' || typeof g.btoa === 'undefined') {
    var alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    function btoa(value) {
      var input = String(value), output = '';
      for (var i = 0; i < input.length; i += 3) {
        var a = input.charCodeAt(i), hasB = i + 1 < input.length, hasC = i + 2 < input.length;
        var b = hasB ? input.charCodeAt(i + 1) : 0;
        var c = hasC ? input.charCodeAt(i + 2) : 0;
        if (a > 255 || b > 255 || c > 255) { throw new g.DOMException('The string contains characters outside of the Latin1 range.', 'InvalidCharacterError'); }
        output += alphabet.charAt(a >> 2);
        output += alphabet.charAt(((a & 3) << 4) | (b >> 4));
        output += hasB ? alphabet.charAt(((b & 15) << 2) | (c >> 6)) : '=';
        output += hasC ? alphabet.charAt(c & 63) : '=';
      }
      return output;
    }
    function atob(value) {
      var source = String(value), input = '';
      for (var sourceIndex = 0; sourceIndex < source.length; sourceIndex++) {
        var whitespace = source.charAt(sourceIndex);
        if (whitespace !== ' ' && whitespace !== '\t' && whitespace !== '\n' &&
            whitespace !== '\r' && whitespace !== '\f') { input += whitespace; }
      }
      if (input.length % 4 === 1) { throw new g.DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError'); }
      var output = '', buffer = 0, bits = 0, padding = false;
      for (var i = 0; i < input.length; i++) {
        var character = input.charAt(i);
        if (character === '=') {
          padding = true;
          if (i < input.length - 2 || (input.length - i) > 2) {
            throw new g.DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError');
          }
          continue;
        }
        if (padding) { throw new g.DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError'); }
        var digit = alphabet.indexOf(character);
        if (digit < 0) { throw new g.DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError'); }
        buffer = (buffer << 6) | digit;
        bits += 6;
        if (bits >= 8) { bits -= 8; output += String.fromCharCode((buffer >> bits) & 255); }
      }
      if (bits === 6 || (bits && (buffer & ((1 << bits) - 1)) !== 0)) {
        throw new g.DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError');
      }
      return output;
    }
    if (typeof g.btoa === 'undefined') { g.btoa = btoa; }
    if (typeof g.atob === 'undefined') { g.atob = atob; }
  }
})(globalThis);"#,
    ),
    (
        "compat-cssom",
        r#"(function (g) {
  'use strict';
  // Constructable stylesheets. Lit builds that assume them assign
  // root.adoptedStyleSheets unconditionally; the adopted rules are rendered
  // as one managed <style> at the end of the root, after its own sheets.
  if (typeof g.CSSStyleSheet === 'undefined') {
    var sheetRules = new WeakMap();
    var sheetRoots = new WeakMap();
    var adoptedOf = new WeakMap();
    var adoptedStyle = new WeakMap();
    function CSSStyleSheet() {
      if (!(this instanceof CSSStyleSheet)) { throw new TypeError("Failed to construct 'CSSStyleSheet'"); }
      sheetRules.set(this, []);
      sheetRoots.set(this, []);
      this.disabled = false;
    }
    function renderAdopted(root) {
      var sheets = adoptedOf.get(root) || [];
      var text = '';
      for (var i = 0; i < sheets.length; i++) {
        if (!sheets[i].disabled) { text += (sheetRules.get(sheets[i]) || []).join('\n') + '\n'; }
      }
      var style = adoptedStyle.get(root);
      if (!style) {
        if (!text) { return; }
        style = document.createElement('style');
        adoptedStyle.set(root, style);
      }
      style.textContent = text;
      var parent = root.nodeType === 9 ? (root.head || root.documentElement) : root;
      if (parent && (style.parentNode !== parent || style.nextSibling)) { parent.appendChild(style); }
    }
    function sheetChanged(sheet) {
      var roots = sheetRoots.get(sheet) || [];
      for (var i = 0; i < roots.length; i++) { renderAdopted(roots[i]); }
    }
    CSSStyleSheet.prototype.replaceSync = function (text) {
      sheetRules.set(this, [String(text)]);
      sheetChanged(this);
    };
    CSSStyleSheet.prototype.replace = function (text) {
      try { this.replaceSync(text); return Promise.resolve(this); } catch (error) { return Promise.reject(error); }
    };
    CSSStyleSheet.prototype.insertRule = function (rule, index) {
      var rules = sheetRules.get(this);
      var at = index === undefined ? 0 : Number(index);
      if (!(at >= 0 && at <= rules.length)) { throw new g.DOMException('index out of range', 'IndexSizeError'); }
      rules.splice(at, 0, String(rule));
      sheetChanged(this);
      return at;
    };
    CSSStyleSheet.prototype.deleteRule = function (index) {
      var rules = sheetRules.get(this);
      if (!(index >= 0 && index < rules.length)) { throw new g.DOMException('index out of range', 'IndexSizeError'); }
      rules.splice(index, 1);
      sheetChanged(this);
    };
    Object.defineProperty(CSSStyleSheet.prototype, 'cssRules', {
      configurable: true,
      get: function () {
        var sheet = this;
        return (sheetRules.get(this) || []).map(function (text) {
          var trimmed = String(text).trim();
          var at = /^@([-a-zA-Z]+)/.exec(trimmed);
          var types = { 'import': 3, media: 4, 'font-face': 5, page: 6, keyframes: 7, '-webkit-keyframes': 7, namespace: 10, supports: 12, charset: 2 };
          var rule = { cssText: trimmed, type: at ? (types[at[1].toLowerCase()] || 0) : 1, parentStyleSheet: sheet };
          if (!at) { rule.selectorText = trimmed.split('{')[0].trim(); }
          return rule;
        });
      }
    });
    function adoptedAccessor() {
      return {
        configurable: true,
        get: function () { return (adoptedOf.get(this) || []).slice(); },
        set: function (sheets) {
          var list = Array.prototype.slice.call(sheets || []);
          for (var i = 0; i < list.length; i++) {
            if (!(list[i] instanceof CSSStyleSheet)) { throw new TypeError('adoptedStyleSheets entries must be CSSStyleSheet'); }
            var roots = sheetRoots.get(list[i]);
            if (roots.indexOf(this) < 0) { roots.push(this); }
          }
          adoptedOf.set(this, list);
          renderAdopted(this);
        }
      };
    }
    if (g.ShadowRoot && g.ShadowRoot.prototype) { Object.defineProperty(g.ShadowRoot.prototype, 'adoptedStyleSheets', adoptedAccessor()); }
    if (g.Document && g.Document.prototype) { Object.defineProperty(g.Document.prototype, 'adoptedStyleSheets', adoptedAccessor()); }
    // A <style> element's sheet is a native object: it is a CSSStyleSheet too.
    Object.defineProperty(CSSStyleSheet, Symbol.hasInstance, {
      configurable: true,
      value: function (value) {
        if (Object.prototype.isPrototypeOf.call(CSSStyleSheet.prototype, Object(value))) { return true; }
        return value !== null && typeof value === 'object' && typeof value.insertRule === 'function'
          && 'cssRules' in value && 'ownerNode' in value;
      }
    });
    g.CSSStyleSheet = CSSStyleSheet;
  }
  if (typeof g.StyleSheet === 'undefined' && typeof g.CSSStyleSheet === 'function') {
    var StyleSheet = function StyleSheet() { throw new TypeError('Illegal constructor'); };
    Object.defineProperty(StyleSheet, Symbol.hasInstance, {
      configurable: true,
      value: function (value) { return value instanceof g.CSSStyleSheet; }
    });
    g.StyleSheet = StyleSheet;
  }
})(globalThis);"#,
    ),
    (
        "compat-dom-parser",
        r#"(function (g) {
  'use strict';
  // DOMParser and document.implementation.createHTMLDocument as a detached
  // html/head/body tree in this document, wrapped in a document-shaped object.
  // innerHTML on detached elements runs no script, as an inert document's
  // parse does. Apps render sanitized HTML this way (Gemini's replies).
  if (typeof g.DOMParser === 'undefined') {
    function inertDocument(title) {
      var html = document.createElement('html');
      var head = document.createElement('head');
      var body = document.createElement('body');
      html.appendChild(head);
      html.appendChild(body);
      if (title !== undefined) {
        var titleElement = document.createElement('title');
        titleElement.textContent = String(title);
        head.appendChild(titleElement);
      }
      var doc = {
        nodeType: 9,
        documentElement: html,
        head: head,
        body: body,
        contentType: 'text/html',
        createElement: function (name, options) { return document.createElement(name, options); },
        createElementNS: function (ns, name) { return document.createElementNS(ns, name); },
        createTextNode: function (text) { return document.createTextNode(text); },
        createComment: function (text) { return document.createComment(text); },
        createDocumentFragment: function () { return document.createDocumentFragment(); },
        createRange: function () { return document.createRange(); },
        createTreeWalker: function (root, show, filter) { return document.createTreeWalker(root, show, filter); },
        createNodeIterator: function (root, show, filter) { return document.createNodeIterator(root, show, filter); },
        createEvent: function (kind) { return document.createEvent(kind); },
        importNode: function (node, deep) { return node.cloneNode(!!deep); },
        adoptNode: function (node) { if (node.parentNode) { node.parentNode.removeChild(node); } return node; },
        querySelector: function (selector) { return html.querySelector(selector); },
        querySelectorAll: function (selector) { return html.querySelectorAll(selector); },
        getElementsByTagName: function (name) { return html.getElementsByTagName(name); },
        getElementsByClassName: function (name) { return html.getElementsByClassName(name); },
        getElementById: function (id) { return html.querySelector('#' + (g.CSS && g.CSS.escape ? g.CSS.escape(String(id)) : String(id))); }
      };
      Object.defineProperty(doc, 'title', {
        configurable: true,
        get: function () { var t = head.querySelector('title'); return t ? t.textContent : ''; },
        set: function (value) { var t = head.querySelector('title'); if (!t) { t = document.createElement('title'); head.appendChild(t); } t.textContent = String(value); }
      });
      Object.defineProperty(doc, 'children', { configurable: true, get: function () { return [html]; } });
      Object.defineProperty(doc, 'firstElementChild', { configurable: true, get: function () { return html; } });
      return doc;
    }
    // Head-only elements found at the start of an HTML string go to head.
    var headOnly = /^(?:base|link|meta|style|title|script|noscript)$/i;
    function DOMParser() {}
    DOMParser.prototype.parseFromString = function (source, type) {
      var text = String(source);
      var kind = String(type);
      if (['text/html', 'text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml'].indexOf(kind) < 0) {
        throw new TypeError("Failed to execute 'parseFromString' on 'DOMParser': unsupported type " + kind);
      }
      var doc = inertDocument();
      doc.contentType = kind;
      var holder = document.createElement('template');
      holder.innerHTML = text.replace(/^\s*<!doctype[^>]*>/i, '');
      var nodes = Array.prototype.slice.call(holder.content.childNodes);
      if (kind !== 'text/html') {
        for (var x = 0; x < nodes.length; x++) {
          if (nodes[x].nodeType === 1) { doc.documentElement = nodes[x]; doc.head = null; doc.body = null; break; }
        }
        return doc;
      }
      var inHead = true;
      for (var i = 0; i < nodes.length; i++) {
        var node = nodes[i];
        var name = node.nodeType === 1 ? node.localName : '';
        if (name === 'html' || name === 'head' || name === 'body') {
          var target = name === 'head' ? doc.head : doc.body;
          if (name === 'html') {
            var parts = Array.prototype.slice.call(node.childNodes);
            for (var k = 0; k < parts.length; k++) {
              var part = parts[k], partName = part.nodeType === 1 ? part.localName : '';
              var into = partName === 'head' ? doc.head : doc.body;
              if (partName === 'head' || partName === 'body') {
                while (part.firstChild) { into.appendChild(part.firstChild); }
              } else { doc.body.appendChild(part); }
            }
          } else {
            while (node.firstChild) { target.appendChild(node.firstChild); }
          }
          inHead = false;
          continue;
        }
        if (inHead && node.nodeType === 1 && headOnly.test(name)) { doc.head.appendChild(node); continue; }
        if (inHead && node.nodeType === 3 && !/\S/.test(node.nodeValue)) { continue; }
        inHead = false;
        doc.body.appendChild(node);
      }
      return doc;
    };
    g.DOMParser = DOMParser;
    if (g.Document && g.Document.prototype && !('implementation' in document)) {
      var implementation = {
        createHTMLDocument: function (title) { return inertDocument(title === undefined ? '' : title); },
        hasFeature: function () { return true; }
      };
      Object.defineProperty(g.Document.prototype, 'implementation', {
        configurable: true,
        get: function () { return implementation; }
      });
    }
  }

  // XMLSerializer over the engine's markup serialization: elements by
  // outerHTML, other nodes by kind, documents and fragments child by child.
  if (typeof g.XMLSerializer === 'undefined') {
    var escapeText = function (text) {
      return String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
    };
    var serializeNode = function (node) {
      if (node == null) throw new TypeError("Failed to execute 'serializeToString' on 'XMLSerializer': parameter 1 is not of type 'Node'.");
      switch (node.nodeType) {
        case 1: return node.outerHTML;
        case 3: return escapeText(node.nodeValue);
        case 4: return '<![CDATA[' + node.nodeValue + ']]>';
        case 7: return '<?' + node.target + ' ' + node.data + '?>';
        case 8: return '<!--' + node.nodeValue + '-->';
        case 10: return '<!DOCTYPE ' + node.name + '>';
        case 9:
          if (!node.childNodes && node.documentElement) return node.documentElement.outerHTML;
          return Array.prototype.map.call(node.childNodes, serializeNode).join('');
        case 11: return Array.prototype.map.call(node.childNodes, serializeNode).join('');
        default: return '';
      }
    };
    function XMLSerializer() {}
    XMLSerializer.prototype.serializeToString = function (node) { return serializeNode(node); };
    g.XMLSerializer = XMLSerializer;
  }
})(globalThis);"#,
    ),
    (
        "compat-traversal",
        r#"(function (g) {
  'use strict';
  // DOM traversal (DOM standard, section 6): TreeWalker and NodeIterator over the
  // live tree through parentNode, firstChild, lastChild and the sibling links.
  function filterNode(traversal, node) {
    if (traversal._active) { throw new g.DOMException('Filter is running', 'InvalidStateError'); }
    var bit = 1 << (node.nodeType - 1);
    if (!(traversal.whatToShow & bit)) { return 3; }
    var filter = traversal.filter;
    if (filter === null || filter === undefined) { return 1; }
    traversal._active = true;
    try {
      var result = typeof filter === 'function' ? filter.call(undefined, node) : filter.acceptNode(node);
      return Number(result) || 0;
    } finally {
      traversal._active = false;
    }
  }
  function checkRoot(root) {
    if (!root || typeof root.nodeType !== 'number') { throw new TypeError('Traversal root must be a Node'); }
  }
  function TreeWalker(root, whatToShow, filter) {
    checkRoot(root);
    this.root = root;
    this.whatToShow = whatToShow === undefined ? 0xffffffff : (whatToShow >>> 0);
    this.filter = filter === undefined ? null : filter;
    this.currentNode = root;
    this._active = false;
  }
  TreeWalker.prototype.parentNode = function () {
    var node = this.currentNode;
    while (node && node !== this.root) {
      node = node.parentNode;
      if (node && filterNode(this, node) === 1) { this.currentNode = node; return node; }
    }
    return null;
  };
  function traverseChildren(walker, first) {
    var node = first ? walker.currentNode.firstChild : walker.currentNode.lastChild;
    while (node) {
      var result = filterNode(walker, node);
      if (result === 1) { walker.currentNode = node; return node; }
      if (result === 3) {
        var child = first ? node.firstChild : node.lastChild;
        if (child) { node = child; continue; }
      }
      while (node) {
        var sibling = first ? node.nextSibling : node.previousSibling;
        if (sibling) { node = sibling; break; }
        var parent = node.parentNode;
        if (!parent || parent === walker.root || parent === walker.currentNode) { return null; }
        node = parent;
      }
    }
    return null;
  }
  TreeWalker.prototype.firstChild = function () { return traverseChildren(this, true); };
  TreeWalker.prototype.lastChild = function () { return traverseChildren(this, false); };
  function traverseSiblings(walker, next) {
    var node = walker.currentNode;
    if (node === walker.root) { return null; }
    while (true) {
      var sibling = next ? node.nextSibling : node.previousSibling;
      while (sibling) {
        node = sibling;
        var result = filterNode(walker, node);
        if (result === 1) { walker.currentNode = node; return node; }
        sibling = next ? node.firstChild : node.lastChild;
        if (result === 2 || !sibling) { sibling = next ? node.nextSibling : node.previousSibling; }
      }
      node = node.parentNode;
      if (!node || node === walker.root) { return null; }
      if (filterNode(walker, node) === 1) { return null; }
    }
  }
  TreeWalker.prototype.nextSibling = function () { return traverseSiblings(this, true); };
  TreeWalker.prototype.previousSibling = function () { return traverseSiblings(this, false); };
  TreeWalker.prototype.previousNode = function () {
    var node = this.currentNode;
    while (node !== this.root) {
      var sibling = node.previousSibling;
      while (sibling) {
        node = sibling;
        var result = filterNode(this, node);
        while (result !== 2 && node.lastChild) {
          node = node.lastChild;
          result = filterNode(this, node);
        }
        if (result === 1) { this.currentNode = node; return node; }
        sibling = node.previousSibling;
      }
      if (node === this.root || !node.parentNode) { return null; }
      node = node.parentNode;
      if (filterNode(this, node) === 1) { this.currentNode = node; return node; }
    }
    return null;
  };
  TreeWalker.prototype.nextNode = function () {
    var node = this.currentNode, result = 1;
    while (true) {
      while (result !== 2 && node.firstChild) {
        node = node.firstChild;
        result = filterNode(this, node);
        if (result === 1) { this.currentNode = node; return node; }
      }
      var sibling = null, temporary = node;
      while (temporary) {
        if (temporary === this.root) { return null; }
        sibling = temporary.nextSibling;
        if (sibling) { node = sibling; break; }
        temporary = temporary.parentNode;
      }
      if (!temporary) { return null; }
      result = filterNode(this, node);
      if (result === 1) { this.currentNode = node; return node; }
    }
  };
  function NodeIterator(root, whatToShow, filter) {
    checkRoot(root);
    this.root = root;
    this.referenceNode = root;
    this.pointerBeforeReferenceNode = true;
    this.whatToShow = whatToShow === undefined ? 0xffffffff : (whatToShow >>> 0);
    this.filter = filter === undefined ? null : filter;
    this._active = false;
  }
  function following(node, root) {
    if (node.firstChild) { return node.firstChild; }
    while (node && node !== root) {
      if (node.nextSibling) { return node.nextSibling; }
      node = node.parentNode;
    }
    return null;
  }
  function preceding(node, root) {
    if (node === root) { return null; }
    var sibling = node.previousSibling;
    if (!sibling) { return node.parentNode; }
    while (sibling.lastChild) { sibling = sibling.lastChild; }
    return sibling;
  }
  function traverseIterator(iterator, next) {
    var node = iterator.referenceNode, before = iterator.pointerBeforeReferenceNode;
    while (true) {
      if (next) {
        if (!before) { node = following(node, iterator.root); if (!node) { return null; } }
        else { before = false; }
      } else {
        if (before) { node = preceding(node, iterator.root); if (!node) { return null; } }
        else { before = true; }
      }
      if (filterNode(iterator, node) === 1) { break; }
    }
    iterator.referenceNode = node;
    iterator.pointerBeforeReferenceNode = before;
    return node;
  }
  NodeIterator.prototype.nextNode = function () { return traverseIterator(this, true); };
  NodeIterator.prototype.previousNode = function () { return traverseIterator(this, false); };
  NodeIterator.prototype.detach = function () {};
  if (typeof g.TreeWalker === 'undefined') { g.TreeWalker = TreeWalker; }
  if (typeof g.NodeIterator === 'undefined') { g.NodeIterator = NodeIterator; }
  function createTreeWalker(root, whatToShow, filter) { return new g.TreeWalker(root, whatToShow, filter); }
  function createNodeIterator(root, whatToShow, filter) { return new g.NodeIterator(root, whatToShow, filter); }
  var targets = [];
  if (g.Document && g.Document.prototype) { targets.push(g.Document.prototype); }
  if (g.document) { targets.push(g.document); }
  for (var t = 0; t < targets.length; t++) {
    try {
      if (typeof targets[t].createTreeWalker !== 'function') { targets[t].createTreeWalker = createTreeWalker; }
      if (typeof targets[t].createNodeIterator !== 'function') { targets[t].createNodeIterator = createNodeIterator; }
    } catch (error) {}
  }
})(globalThis);"#,
    ),
    (
        "compat-observers",
        r#"(function (g) {
  'use strict';
  // Initial observation records are delivered after the observing script
  // returns, as in browsers, never synchronously inside observe().
  function observerDelivery(callback) {
    if (typeof g.queueMicrotask === 'function') { g.queueMicrotask(callback); }
    else if (typeof g.Promise === 'function') { g.Promise.resolve().then(callback); }
    else if (typeof g.setTimeout === 'function') { g.setTimeout(callback, 0); }
  }

  if (typeof g.ResizeObserver === 'undefined') {
    function ResizeObserver(callback) {
      if (typeof callback !== 'function') { throw new g.TypeError('ResizeObserver callback must be callable'); }
      this._callback = callback;
      this._targets = new g.Set();
    }
    ResizeObserver.prototype.observe = function (target) {
      if (!target || this._targets.has(target)) { return; }
      this._targets.add(target);
      var rect = typeof target.getBoundingClientRect === 'function'
        ? target.getBoundingClientRect() : { x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 };
      var entry = { target: target, contentRect: rect, contentBoxSize: [{ inlineSize: rect.width || 0, blockSize: rect.height || 0 }], borderBoxSize: [{ inlineSize: rect.width || 0, blockSize: rect.height || 0 }], devicePixelContentBoxSize: [{ inlineSize: rect.width || 0, blockSize: rect.height || 0 }] };
      var observer = this;
      observerDelivery(function () {
        if (observer._targets.has(target)) { observer._callback([entry], observer); }
      });
    };
    ResizeObserver.prototype.unobserve = function (target) {
      this._targets.delete(target);
    };
    ResizeObserver.prototype.disconnect = function () { this._targets.clear(); };
    g.ResizeObserver = ResizeObserver;
  }

  if (typeof g.IntersectionObserver === 'undefined') {
    function IntersectionObserver(callback, options) {
      if (typeof callback !== 'function') { throw new g.TypeError('IntersectionObserver callback must be callable'); }
      this._callback = callback;
      this._targets = new g.Set();
      this.root = options && options.root || null;
      this.rootMargin = options && options.rootMargin || '0px';
      this.thresholds = options && options.threshold !== undefined
        ? (Array.isArray(options.threshold) ? options.threshold.slice() : [options.threshold]) : [0];
    }
    IntersectionObserver.prototype.observe = function (target) {
      if (!target || this._targets.has(target)) { return; }
      this._targets.add(target);
      var rect = typeof target.getBoundingClientRect === 'function'
        ? target.getBoundingClientRect() : { x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 };
      var width = Number(g.innerWidth) || 0, height = Number(g.innerHeight) || 0;
      var left = Math.max(0, rect.left || 0), top = Math.max(0, rect.top || 0);
      var right = Math.min(width, rect.right === undefined ? left + (rect.width || 0) : rect.right);
      var bottom = Math.min(height, rect.bottom === undefined ? top + (rect.height || 0) : rect.bottom);
      var intersectionWidth = Math.max(0, right - left), intersectionHeight = Math.max(0, bottom - top);
      var area = Math.max(0, rect.width || 0) * Math.max(0, rect.height || 0);
      var intersectionArea = intersectionWidth * intersectionHeight;
      var entry = {
        time: g.performance && typeof g.performance.now === 'function' ? g.performance.now() : 0,
        target: target, rootBounds: null, boundingClientRect: rect,
        intersectionRect: { x: left, y: top, left: left, top: top, right: right, bottom: bottom, width: intersectionWidth, height: intersectionHeight },
        isIntersecting: intersectionWidth > 0 && intersectionHeight > 0,
        intersectionRatio: area > 0 ? intersectionArea / area : 0
      };
      var observer = this;
      observerDelivery(function () {
        if (observer._targets.has(target)) { observer._callback([entry], observer); }
      });
    };
    IntersectionObserver.prototype.unobserve = function (target) {
      this._targets.delete(target);
    };
    IntersectionObserver.prototype.disconnect = function () { this._targets.clear(); };
    IntersectionObserver.prototype.takeRecords = function () { return []; };
    g.IntersectionObserver = IntersectionObserver;
  }
})(globalThis);"#,
    ),
    (
        "compat-path2d",
        r#"(function (g) {
  'use strict';
  if (typeof g.Path2D === 'undefined') {
    function finiteNumber(value) {
      var number = Number(value);
      if (!Number.isFinite(number)) { throw new g.TypeError('Path coordinates must be finite numbers'); }
      return number;
    }
    function requireArgs(args, count, name) {
      if (args.length < count) { throw new g.TypeError("Failed to execute '" + name + "': not enough arguments"); }
    }
    function copyCommands(commands) {
      var copy = [];
      for (var i = 0; i < commands.length; i++) {
        copy.push({ op: commands[i].op, n: commands[i].n.slice(), matrix: commands[i].matrix.slice() });
      }
      return copy;
    }
    function command(op, values, matrix) { return { op: op, n: values, matrix: matrix || [1, 0, 0, 1, 0, 0] }; }
    function composeMatrix(outer, inner) {
      return [outer[0] * inner[0] + outer[2] * inner[1], outer[1] * inner[0] + outer[3] * inner[1],
        outer[0] * inner[2] + outer[2] * inner[3], outer[1] * inner[2] + outer[3] * inner[3],
        outer[0] * inner[4] + outer[2] * inner[5] + outer[4], outer[1] * inner[4] + outer[3] * inner[5] + outer[5]];
    }
    function matrixValues(matrix) {
      if (matrix === undefined || matrix === null) { return [1, 0, 0, 1, 0, 0]; }
      var a = matrix.a !== undefined ? matrix.a : matrix.m11;
      var b = matrix.b !== undefined ? matrix.b : matrix.m12;
      var c = matrix.c !== undefined ? matrix.c : matrix.m21;
      var d = matrix.d !== undefined ? matrix.d : matrix.m22;
      var e = matrix.e !== undefined ? matrix.e : matrix.m41;
      var f = matrix.f !== undefined ? matrix.f : matrix.m42;
      var values = [a === undefined ? 1 : a, b === undefined ? 0 : b, c === undefined ? 0 : c,
        d === undefined ? 1 : d, e === undefined ? 0 : e, f === undefined ? 0 : f];
      for (var i = 0; i < values.length; i++) { values[i] = finiteNumber(values[i]); }
      return values;
    }
    function Path2D(path) {
      if (!(this instanceof Path2D)) { throw new g.TypeError("Failed to construct 'Path2D': use new"); }
      this._commands = [];
      if (path === undefined) { return; }
      if (path instanceof Path2D) { this._commands = copyCommands(path._commands); return; }
      if (typeof path === 'string') {
        if (typeof g.__chuzzCanvas2D !== 'function') { throw new g.DOMException('SVG path parsing is unavailable.', 'NotSupportedError'); }
        var parsed = g.__chuzzCanvas2D({ action: 'path', value: path });
        if (!Array.isArray(parsed)) { throw new g.SyntaxError('The SVG path data is invalid.'); }
        this._commands = copyCommands(parsed);
        return;
      }
      throw new g.TypeError('Path2D argument must be a Path2D or SVG path string');
    }
    Path2D.prototype.addPath = function (path, transform) {
      requireArgs(arguments, 1, 'addPath');
      if (!(path instanceof Path2D)) { throw new g.TypeError("Failed to execute 'addPath': argument is not a Path2D"); }
      var matrix = matrixValues(transform);
      var commands = copyCommands(path._commands);
      for (var i = 0; i < commands.length; i++) { commands[i].matrix = composeMatrix(matrix, commands[i].matrix); }
      for (var j = 0; j < commands.length; j++) { this._commands.push(commands[j]); }
    };
    Path2D.prototype.moveTo = function (x, y) { requireArgs(arguments, 2, 'moveTo'); this._commands.push(command('moveTo', [finiteNumber(x), finiteNumber(y)])); };
    Path2D.prototype.lineTo = function (x, y) { requireArgs(arguments, 2, 'lineTo'); this._commands.push(command('lineTo', [finiteNumber(x), finiteNumber(y)])); };
    Path2D.prototype.bezierCurveTo = function (a, b, c, d, e, f) {
      requireArgs(arguments, 6, 'bezierCurveTo');
      this._commands.push(command('bezierCurveTo', [finiteNumber(a), finiteNumber(b), finiteNumber(c), finiteNumber(d), finiteNumber(e), finiteNumber(f)]));
    };
    Path2D.prototype.quadraticCurveTo = function (a, b, c, d) {
      requireArgs(arguments, 4, 'quadraticCurveTo');
      this._commands.push(command('quadraticCurveTo', [finiteNumber(a), finiteNumber(b), finiteNumber(c), finiteNumber(d)]));
    };
    Path2D.prototype.arc = function (x, y, radius, start, end, counterclockwise) {
      requireArgs(arguments, 5, 'arc');
      x = finiteNumber(x); y = finiteNumber(y); radius = finiteNumber(radius); start = finiteNumber(start); end = finiteNumber(end);
      if (radius < 0) { throw new g.DOMException('The radius provided is negative.', 'IndexSizeError'); }
      this._commands.push(command('arc', [x, y, radius, start, end, !!counterclockwise ? 1 : 0]));
    };
    Path2D.prototype.arcTo = function (x1, y1, x2, y2, radius) {
      requireArgs(arguments, 5, 'arcTo');
      x1 = finiteNumber(x1); y1 = finiteNumber(y1); x2 = finiteNumber(x2); y2 = finiteNumber(y2); radius = finiteNumber(radius);
      if (radius < 0) { throw new g.DOMException('The radius provided is negative.', 'IndexSizeError'); }
      this._commands.push(command('arcTo', [x1, y1, x2, y2, radius]));
    };
    Path2D.prototype.ellipse = function (x, y, rx, ry, rotation, start, end, counterclockwise) {
      requireArgs(arguments, 7, 'ellipse');
      x = finiteNumber(x); y = finiteNumber(y); rx = finiteNumber(rx); ry = finiteNumber(ry);
      rotation = finiteNumber(rotation); start = finiteNumber(start); end = finiteNumber(end);
      if (rx < 0 || ry < 0) { throw new g.DOMException('The radii provided are negative.', 'IndexSizeError'); }
      this._commands.push(command('ellipse', [x, y, rx, ry, rotation, start, end, !!counterclockwise ? 1 : 0]));
    };
    Path2D.prototype.rect = function (x, y, width, height) {
      requireArgs(arguments, 4, 'rect');
      this._commands.push(command('rect', [finiteNumber(x), finiteNumber(y), finiteNumber(width), finiteNumber(height)]));
    };
    Path2D.prototype.roundRect = function (x, y, width, height, radii) {
      requireArgs(arguments, 4, 'roundRect');
      x = finiteNumber(x); y = finiteNumber(y); width = finiteNumber(width); height = finiteNumber(height);
      var list = arguments.length < 5 || radii === undefined ? [0] : Array.isArray(radii) ? radii.slice() : [radii];
      if (list.length < 1 || list.length > 4) { throw new g.RangeError('roundRect radii must contain between one and four values'); }
      for (var i = 0; i < list.length; i++) {
        var radius = list[i], pair = Array.isArray(radius) ? radius.slice() :
          radius && typeof radius === 'object' ? [radius.x === undefined ? 0 : radius.x, radius.y === undefined ? 0 : radius.y] : [radius, radius];
        if (pair.length !== 2) { throw new g.TypeError('Each roundRect radius must be a number or pair'); }
        pair[0] = finiteNumber(pair[0]); pair[1] = finiteNumber(pair[1]);
        if (pair[0] < 0 || pair[1] < 0) { throw new g.DOMException('The radii provided are negative.', 'IndexSizeError'); }
        list[i] = pair;
      }
      var expanded = list.length === 1 ? [list[0], list[0], list[0], list[0]] :
        list.length === 2 ? [list[0], list[1], list[0], list[1]] :
        list.length === 3 ? [list[0], list[1], list[2], list[1]] : list;
      if (width < 0) { x += width; width = -width; expanded = [expanded[1], expanded[0], expanded[3], expanded[2]]; }
      if (height < 0) { y += height; height = -height; expanded = [expanded[3], expanded[2], expanded[1], expanded[0]]; }
      var values = [x, y, width, height];
      for (var j = 0; j < expanded.length; j++) { values.push(expanded[j][0], expanded[j][1]); }
      this._commands.push(command('roundRect', values));
    };
    Path2D.prototype.closePath = function () { this._commands.push(command('closePath', [])); };
    g.Path2D = Path2D;
  }
})(globalThis);"#,
    ),
    (
        "compat-legacy-uri",
        r#"(function (g) {
  'use strict';
  if (typeof g.escape === 'undefined') {
    g.escape = function (value) {
      var input = String(value), output = '', hex = '0123456789ABCDEF';
      for (var i = 0; i < input.length; i++) {
        var code = input.charCodeAt(i);
        if ((code >= 65 && code <= 90) || (code >= 97 && code <= 122) ||
            (code >= 48 && code <= 57) || code === 64 || code === 42 ||
            code === 95 || code === 43 || code === 45 || code === 46 || code === 47) {
          output += input.charAt(i);
        } else if (code < 256) {
          output += '%' + hex.charAt((code >> 4) & 15) + hex.charAt(code & 15);
        } else {
          output += '%u' + hex.charAt((code >> 12) & 15) + hex.charAt((code >> 8) & 15) +
            hex.charAt((code >> 4) & 15) + hex.charAt(code & 15);
        }
      }
      return output;
    };
  }
  if (typeof g.unescape === 'undefined') {
    g.unescape = function (value) {
      var input = String(value), output = '', i = 0;
      while (i < input.length) {
        if (input.charAt(i) === '%' && input.charAt(i + 1) === 'u' && i + 5 < input.length) {
          var unicode = parseInt(input.substring(i + 2, i + 6), 16);
          if (!isNaN(unicode)) { output += String.fromCharCode(unicode); i += 6; continue; }
        }
        if (input.charAt(i) === '%' && i + 2 < input.length) {
          var byte = parseInt(input.substring(i + 1, i + 3), 16);
          if (!isNaN(byte)) { output += String.fromCharCode(byte); i += 3; continue; }
        }
        output += input.charAt(i++);
      }
      return output;
    };
  }
})(globalThis);"#,
    ),
    (
        "compat-streams",
        r#"(function (g) {
  'use strict';
  if (typeof g.ReadableStream === 'undefined') {
    function ReadableStream(underlyingSource) {
      var source = underlyingSource || {};
      var queue = [];
      var waitReads = [];
      var state = 'readable';
      var storedError = undefined;
      var locked = false;
      var pulling = false;
      var closedResolve = null, closedReject = null;
      var closedPromise = new Promise(function (res, rej) { closedResolve = res; closedReject = rej; });
      function flushReads() {
        while (waitReads.length > 0 && (queue.length > 0 || state !== 'readable')) {
          var req = waitReads.shift();
          if (queue.length > 0) {
            req.resolve({ value: queue.shift(), done: false });
          } else if (state === 'closed') {
            req.resolve({ value: undefined, done: true });
          } else {
            req.reject(storedError);
          }
        }
      }
      var controller = {
        get desiredSize() { return state === 'closed' ? 0 : (state === 'errored' ? null : Math.max(0, 1 - queue.length)); },
        enqueue: function (chunk) {
          if (state !== 'readable') { throw new TypeError('ReadableStream is not readable'); }
          queue.push(chunk);
          flushReads();
        },
        close: function () {
          if (state !== 'readable') { return; }
          state = 'closed';
          flushReads();
          if (closedResolve) { closedResolve(undefined); closedResolve = null; closedReject = null; }
        },
        error: function (err) {
          if (state !== 'readable') { return; }
          state = 'errored';
          storedError = err;
          queue.length = 0;
          flushReads();
          if (closedReject) { closedReject(err); closedResolve = null; closedReject = null; }
        }
      };
      this._getReader = function () {
        if (locked) { throw new TypeError('ReadableStream is locked'); }
        locked = true;
        return {
          closed: closedPromise,
          read: function () {
            if (queue.length > 0) {
              return Promise.resolve({ value: queue.shift(), done: false });
            }
            if (state === 'closed') {
              return Promise.resolve({ value: undefined, done: true });
            }
            if (state === 'errored') {
              return Promise.reject(storedError);
            }
            if (typeof source.pull === 'function' && !pulling) {
              pulling = true;
              Promise.resolve().then(function () { return source.pull(controller); }).then(
                function () { pulling = false; flushReads(); },
                function (e) { pulling = false; controller.error(e); }
              );
            }
            return new Promise(function (resolve, reject) {
              waitReads.push({ resolve: resolve, reject: reject });
            });
          },
          cancel: function (reason) {
            locked = false;
            return stream.cancel(reason);
          },
          releaseLock: function () { locked = false; }
        };
      };
      this.cancel = function (reason) {
        if (state === 'closed') { return Promise.resolve(undefined); }
        if (state === 'errored') { return Promise.reject(storedError); }
        state = 'closed';
        queue.length = 0;
        flushReads();
        if (closedResolve) { closedResolve(undefined); closedResolve = null; closedReject = null; }
        if (typeof source.cancel === 'function') {
          return Promise.resolve().then(function () { return source.cancel(reason); }).then(function () { return undefined; });
        }
        return Promise.resolve(undefined);
      };
      this.getReader = function () { return this._getReader(); };
      this.pipeThrough = function (transform) {
        this.pipeTo(transform.writable);
        return transform.readable;
      };
      this.pipeTo = function (dest) {
        var reader = this.getReader();
        var writer = dest.getWriter();
        function pump() {
          return reader.read().then(function (res) {
            if (res.done) { return writer.close(); }
            return Promise.resolve(writer.write(res.value)).then(pump);
          });
        }
        return pump().catch(function (err) {
          if (typeof writer.abort === 'function') { writer.abort(err); }
          throw err;
        });
      };
      this.tee = function () {
        var reader = this.getReader();
        var c1, c2;
        var s1 = new ReadableStream({ start: function (c) { c1 = c; } });
        var s2 = new ReadableStream({ start: function (c) { c2 = c; } });
        function pump() {
          reader.read().then(function (res) {
            if (res.done) { c1.close(); c2.close(); return; }
            c1.enqueue(res.value);
            c2.enqueue(res.value);
            pump();
          }, function (err) { c1.error(err); c2.error(err); });
        }
        pump();
        return [s1, s2];
      };
      Object.defineProperty(this, 'locked', { get: function () { return locked; } });
      var stream = this;
      if (typeof source.start === 'function') {
        try {
          var startRes = source.start(controller);
          if (startRes && typeof startRes.then === 'function') {
            startRes.then(null, function (e) { controller.error(e); });
          }
        } catch (e) {
          controller.error(e);
        }
      }
    }
    g.ReadableStream = ReadableStream;
  }
  if (typeof g.WritableStream === 'undefined') {
    function WritableStream(underlyingSink) {
      var sink = underlyingSink || {};
      var locked = false;
      var closed = false;
      var controller = { error: function () { closed = true; } };
      if (typeof sink.start === 'function') { sink.start(controller); }
      Object.defineProperty(this, 'locked', { get: function () { return locked; } });
      this.getWriter = function () {
        if (locked) { throw new TypeError('WritableStream is locked'); }
        locked = true;
        return {
          ready: Promise.resolve(undefined),
          closed: Promise.resolve(undefined),
          write: function (chunk) {
            if (typeof sink.write === 'function') {
              return Promise.resolve().then(function () { return sink.write(chunk, controller); });
            }
            return Promise.resolve(undefined);
          },
          close: function () {
            closed = true;
            locked = false;
            if (typeof sink.close === 'function') {
              return Promise.resolve().then(function () { return sink.close(); });
            }
            return Promise.resolve(undefined);
          },
          abort: function (reason) {
            closed = true;
            locked = false;
            if (typeof sink.abort === 'function') {
              return Promise.resolve().then(function () { return sink.abort(reason); });
            }
            return Promise.resolve(undefined);
          },
          releaseLock: function () { locked = false; }
        };
      };
      this.abort = function (reason) { return this.getWriter().abort(reason); };
      this.close = function () { return this.getWriter().close(); };
    }
    g.WritableStream = WritableStream;
  }
  if (typeof g.TransformStream === 'undefined') {
    function TransformStream(transformer) {
      var tf = transformer || {};
      var rc = null;
      this.readable = new g.ReadableStream({ start: function (c) { rc = c; } });
      this.writable = new g.WritableStream({
        write: function (chunk) {
          if (typeof tf.transform === 'function') {
            return tf.transform(chunk, rc);
          }
          rc.enqueue(chunk);
        },
        close: function () {
          if (typeof tf.flush === 'function') {
            return Promise.resolve(tf.flush(rc)).then(function () { rc.close(); });
          }
          rc.close();
        },
        abort: function (reason) { rc.error(reason); }
      });
    }
    g.TransformStream = TransformStream;
  }
})(globalThis);"#,
    ),
    (
        "compat-intl",
        r#"(function (g) {
  'use strict';
  if (typeof __chuzzFormatDecimal === 'function') {
    function NumberFormat(locales, options) {
      if (!(this instanceof NumberFormat)) return new NumberFormat(locales, options);
      var locale = Array.isArray(locales) ? locales[0] : locales;
      locale = locale === undefined ? 'en-US' : String(locale);
      options = options || {};
      if (options.style && options.style !== 'decimal') throw new RangeError('number style is unavailable');
      var allowed = ['style'];
      var names = Object.keys(options);
      for (var i = 0; i < names.length; i++) if (allowed.indexOf(names[i]) < 0) throw new RangeError('number format option is unavailable');
      __chuzzFormatDecimal(locale, '0');
      this.format = function (value) {
        var number = Number(value);
        if (!Number.isFinite(number)) throw new RangeError('non-finite number formatting is unavailable');
        var decimal = number.toFixed(3);
        if (decimal.indexOf('.') >= 0) {
          while (decimal.charAt(decimal.length - 1) === '0') decimal = decimal.substring(0, decimal.length - 1);
          if (decimal.charAt(decimal.length - 1) === '.') decimal = decimal.substring(0, decimal.length - 1);
        }
        if (number === 0 && 1 / number < 0) decimal = '-0';
        return __chuzzFormatDecimal(locale, decimal);
      };
      this.resolvedOptions = function () { return { locale: locale, style: 'decimal', useGrouping: true }; };
    }
    if (!g.Intl) { g.Intl = {}; }
    g.Intl.NumberFormat = NumberFormat;
  }
})(globalThis);"#,
    ),
    (
        "compat-abort",
        r#"(function (g) {
  'use strict';
  if (typeof g.AbortSignal === 'undefined' || typeof g.AbortController === 'undefined') {
    function AbortSignal() {
      this.aborted = false;
      this.reason = undefined;
      this.onabort = null;
      this._listeners = [];
    }
    AbortSignal.prototype.addEventListener = function (type, callback) {
      if (type === 'abort' && typeof callback === 'function') { this._listeners.push(callback); }
    };
    AbortSignal.prototype.removeEventListener = function (type, callback) {
      if (type !== 'abort') { return; }
      var remaining = [];
      for (var i = 0; i < this._listeners.length; i++) {
        if (this._listeners[i] !== callback) { remaining.push(this._listeners[i]); }
      }
      this._listeners = remaining;
    };
    AbortSignal.prototype.throwIfAborted = function () {
      if (this.aborted) { throw this.reason; }
    };
    AbortSignal.abort = function (reason) {
      var signal = new AbortSignal();
      signal.aborted = true;
      signal.reason = arguments.length ? reason : new g.DOMException('The operation was aborted.', 'AbortError');
      return signal;
    };
    AbortSignal.timeout = function (milliseconds) {
      var ms = Number(milliseconds);
      if (!isFinite(ms) || ms < 0) { throw new TypeError('Invalid timeout'); }
      var controller = new AbortController();
      setTimeout(function () {
        controller.abort(new g.DOMException('The operation timed out.', 'TimeoutError'));
      }, ms);
      return controller.signal;
    };
    AbortSignal.any = function (signals) {
      var controller = new AbortController();
      var list = Array.prototype.slice.call(signals || []);
      for (var i = 0; i < list.length; i++) {
        if (list[i] && list[i].aborted) {
          controller.abort(list[i].reason);
          return controller.signal;
        }
      }
      for (var j = 0; j < list.length; j++) {
        (function (sig) {
          if (sig && typeof sig.addEventListener === 'function') {
            sig.addEventListener('abort', function () {
              controller.abort(sig.reason);
            });
          }
        })(list[j]);
      }
      return controller.signal;
    };
    function AbortController() { this.signal = new AbortSignal(); }
    AbortController.prototype.abort = function (reason) {
      var signal = this.signal;
      if (signal.aborted) { return; }
      signal.aborted = true;
      signal.reason = arguments.length ? reason : new g.DOMException('The operation was aborted.', 'AbortError');
      var event = { type: 'abort', target: signal, currentTarget: signal };
      var listeners = signal._listeners.slice();
      for (var i = 0; i < listeners.length; i++) { listeners[i].call(signal, event); }
      if (typeof signal.onabort === 'function') { signal.onabort.call(signal, event); }
    };
    if (typeof g.AbortSignal === 'undefined') { g.AbortSignal = AbortSignal; }
    g.AbortController = AbortController;
  }
})(globalThis);"#,
    ),
    (
        "compat-binary",
        r#"(function (g) {
  'use strict';
  if (typeof g.TextEncoder === 'undefined' && typeof __chuzzEncodeUtf8 === 'function') {
    function TextEncoder() { this.encoding = 'utf-8'; }
    TextEncoder.prototype.encode = function (text) { return __chuzzEncodeUtf8(text === undefined ? '' : String(text)); };
    g.TextEncoder = TextEncoder;
  }
  if (typeof g.TextDecoder === 'undefined' && typeof __chuzzDecodeUtf8 === 'function') {
    function TextDecoder(label) {
      var normalized = label === undefined ? 'utf-8' : String(label).toLowerCase();
      if (normalized !== 'utf-8' && normalized !== 'utf8') { throw new RangeError('The encoding label is unsupported.'); }
      this.encoding = 'utf-8';
    }
    TextDecoder.prototype.decode = function (input) {
      if (input === undefined) { return ''; }
      return __chuzzDecodeUtf8(__chuzzCopyBytes(input));
    };
    g.TextDecoder = TextDecoder;
  }
  if (typeof g.Blob === 'undefined' && typeof __chuzzEncodeUtf8 === 'function') {
    function Blob(parts, options) {
      var pieces = [], total = 0, list = parts || [];
      for (var i = 0; i < list.length; i++) {
        var part = list[i], bytes;
        if (typeof part === 'string') { bytes = __chuzzEncodeUtf8(part); }
        else { bytes = __chuzzCopyBytes(part); }
        pieces.push(bytes); total += bytes.length;
      }
      var joined = new Uint8Array(total), offset = 0;
      for (var p = 0; p < pieces.length; p++) { joined.set(pieces[p], offset); offset += pieces[p].length; }
      this._bytes = joined;
      this.size = total;
      this.type = options && options.type ? String(options.type).toLowerCase() : '';
    }
    Blob.prototype.arrayBuffer = function () { return Promise.resolve(this._bytes.buffer); };
    Blob.prototype.text = function () { return Promise.resolve(__chuzzDecodeUtf8(this._bytes)); };
    g.Blob = Blob;
  }
})(globalThis);"#,
    ),
    (
        "compat-message-channel",
        r#"(function (g) {
  'use strict';
  if (typeof g.MessageChannel === 'undefined') {
    function MessagePort() { this.onmessage = null; this._listeners = []; this._closed = false; this._peer = null; }
    MessagePort.prototype.addEventListener = function (type, callback) {
      if (type === 'message' && typeof callback === 'function') { this._listeners.push(callback); }
    };
    MessagePort.prototype.removeEventListener = function (type, callback) {
      if (type !== 'message') { return; }
      var kept = [];
      for (var i = 0; i < this._listeners.length; i++) { if (this._listeners[i] !== callback) { kept.push(this._listeners[i]); } }
      this._listeners = kept;
    };
    MessagePort.prototype.close = function () { this._closed = true; };
    MessagePort.prototype.start = function () {};
    MessagePort.prototype.postMessage = function (data) {
      var target = this._peer;
      if (!target || target._closed) { return; }
      setTimeout(function () {
        if (target._closed) { return; }
        var event = { type: 'message', data: data, target: target, currentTarget: target };
        if (typeof target.onmessage === 'function') { target.onmessage.call(target, event); }
        var listeners = target._listeners.slice();
        for (var i = 0; i < listeners.length; i++) { listeners[i].call(target, event); }
      }, 0);
    };
    function MessageChannel() {
      this.port1 = new MessagePort(); this.port2 = new MessagePort();
      this.port1._peer = this.port2; this.port2._peer = this.port1;
    }
    g.MessageChannel = MessageChannel;
  }
})(globalThis);"#,
    ),
    (
        "compat-custom-elements",
        r#"(function (g) {
  'use strict';
  var saved = g.__chuzzNativeCE;
  var registry = (saved && saved.registry) || g.customElements || {};
  var nativeDefine = saved ? saved.define : registry.define;
  var nativeGet = saved ? saved.get : registry.get;
  var definitions = {}, waiters = {};
  try {
    registry.define = function (name, constructor) {
      name = String(name).toLowerCase();
      if (definitions[name] || (typeof nativeGet === 'function' && nativeGet.call(registry, name))) {
        throw new g.DOMException('The name has already been used.', 'NotSupportedError');
      }
      if (typeof nativeDefine === 'function') {
        // observedAttributes is a sequence<DOMString>: any iterable (Lit returns a spread of
        // Map keys, others a Set or generator), each item converted with String. The native
        // registry reads an array of strings, so hand it one for the duration of the call.
        var observed = constructor.observedAttributes;
        var own = Object.prototype.hasOwnProperty.call(constructor, 'observedAttributes');
        var desc = own ? Object.getOwnPropertyDescriptor(constructor, 'observedAttributes') : null;
        var shadowed = false;
        if (observed !== undefined && observed !== null) {
          try {
            Object.defineProperty(constructor, 'observedAttributes', { value: Array.from(observed, String), configurable: true });
            shadowed = true;
          } catch (error) { /* A frozen constructor keeps its own value. */ }
        }
        try {
          nativeDefine.call(registry, name, constructor);
        } finally {
          if (shadowed) {
            if (desc) { Object.defineProperty(constructor, 'observedAttributes', desc); }
            else { delete constructor.observedAttributes; }
          }
        }
      }
      definitions[name] = constructor;
      var pending = waiters[name] || [];
      waiters[name] = [];
      for (var i = 0; i < pending.length; i++) { pending[i](constructor); }
    };
    registry.get = function (name) {
      name = String(name).toLowerCase();
      return definitions[name] || (typeof nativeGet === 'function' ? nativeGet.call(registry, name) : undefined);
    };
    registry.whenDefined = function (name) {
      name = String(name).toLowerCase();
      var defined = registry.get(name);
      if (defined) { return Promise.resolve(defined); }
      return new Promise(function (resolve) {
        if (!waiters[name]) { waiters[name] = []; }
        waiters[name].push(resolve);
      });
    };
    if (typeof registry.upgrade !== 'function') { registry.upgrade = function () {}; }
    g.customElements = registry;
  } catch (error) { /* A native registry may be read-only; leave its APIs intact. */ }
})(globalThis);"#,
    ),
];

pub(crate) fn lazy_source(name: &str) -> Option<&'static str> {
    LAZY_COMPAT
        .iter()
        .find(|(entry, _)| *entry == name)
        .map(|(_, source)| *source)
}

const COMPAT: &str = r#"(function (g) {
  'use strict';

  var run = g.eval;
  var lazyLoaded = {};
  var lazyStubs = {};
  var lazyCleanups = {};
  function trackStub(bundle, obj, prop, stub, linkProto) {
    (lazyStubs[bundle] || (lazyStubs[bundle] = [])).push([obj, prop, stub, linkProto]);
  }
  function onLazyLoad(bundle, fn) {
    (lazyCleanups[bundle] || (lazyCleanups[bundle] = [])).push(fn);
  }
  function loadLazy(name) {
    if (lazyLoaded[name]) { return; }
    lazyLoaded[name] = true;
    var cleanups = lazyCleanups[name];
    if (cleanups) {
      delete lazyCleanups[name];
      for (var c = 0; c < cleanups.length; c++) { cleanups[c](); }
    }
    var stubs = lazyStubs[name];
    if (stubs) {
      delete lazyStubs[name];
      for (var i = 0; i < stubs.length; i++) {
        var entry = stubs[i];
        if (entry[0][entry[1]] === entry[2]) {
          entry[0][entry[1]] = undefined;
          try { delete entry[0][entry[1]]; } catch (_) {}
        }
      }
    }
    var src = typeof __chuzzBootstrapSource === 'function' ? __chuzzBootstrapSource(name) : null;
    if (src) { run(src); }
    if (stubs) {
      for (var j = 0; j < stubs.length; j++) {
        var e = stubs[j];
        if (e[3]) {
          var real = e[0][e[1]];
          if (real && real !== e[2] && real.prototype && e[2].prototype) {
            try { Object.setPrototypeOf(e[2].prototype, real.prototype); } catch (_) {}
          }
        }
      }
    }
  }
  // Always install real function/constructor stubs on globalThis (never getters)
  // so bare typeof X and new X() work in Ekojit without invoking global getters.
  function lazyCtor(bundle, name) {
    if (g[name] !== undefined) { return null; }
    var stub = function () {
      loadLazy(bundle);
      var C = g[name];
      if (typeof C !== 'function' || C === stub) { throw new TypeError(name + ' is unavailable'); }
      if (new.target) { return Reflect.construct(C, arguments, new.target); }
      return C.apply(this, arguments);
    };
    g[name] = stub;
    trackStub(bundle, g, name, stub, true);
    return stub;
  }
  function lazyFn(bundle, name) {
    if (g[name] !== undefined) { return null; }
    var stub = function () {
      loadLazy(bundle);
      var fn = g[name];
      if (typeof fn !== 'function' || fn === stub) { throw new TypeError(name + ' is unavailable'); }
      return fn.apply(this, arguments);
    };
    g[name] = stub;
    trackStub(bundle, g, name, stub, false);
    return stub;
  }

  function define(name, value) {
    if (g[name] === undefined) { g[name] = value; }
  }

  if (typeof g.BigInt !== 'function') {
    var bigIntStub = lazyFn('compat-bigint', 'BigInt');
    if (bigIntStub) {
      bigIntStub.asUintN = function (bits, value) { loadLazy('compat-bigint'); return g.BigInt.asUintN(bits, value); };
      bigIntStub.asIntN = function (bits, value) { loadLazy('compat-bigint'); return g.BigInt.asIntN(bits, value); };
    }
  }

  var P = g.Promise;
  var D = g.Date;
  var Dp = D && D.prototype;
  var Sp = String.prototype;
  if (typeof g.Error === 'undefined' ||
      typeof g.encodeURIComponent !== 'function' ||
      typeof g.encodeURI !== 'function' ||
      typeof g.decodeURIComponent !== 'function' ||
      typeof g.decodeURI !== 'function' ||
      typeof Number.isSafeInteger !== 'function' ||
      (typeof P === 'function' && (
        typeof P.all !== 'function' ||
        typeof P.allSettled !== 'function' ||
        typeof P.race !== 'function'
      )) ||
      (typeof D === 'function' && (
        typeof D.now !== 'function' ||
        typeof D.parse !== 'function' ||
        typeof D.UTC !== 'function' ||
        (Dp && typeof Dp.getFullYear !== 'function')
      )) ||
      typeof Sp.repeat !== 'function' ||
      typeof Sp.padEnd !== 'function' ||
      typeof Sp.padStart !== 'function' ||
      typeof Sp.trimStart !== 'function' ||
      typeof Sp.trimEnd !== 'function' ||
      Sp.charAt === undefined ||
      Sp.substr === undefined) {
    loadLazy('compat-es-fallback');
  }
  lazyCtor('compat-es-fallback', 'AggregateError');
  if (typeof P === 'function') {
    if (typeof g.Promise.any !== 'function') {
      var anyStub = function (iterable) {
        loadLazy('compat-es-fallback');
        return g.Promise.any.call(this, iterable);
      };
      g.Promise.any = anyStub;
      trackStub('compat-es-fallback', g.Promise, 'any', anyStub, false);
    }
    if (typeof g.Promise.withResolvers !== 'function') {
      g.Promise.withResolvers = function () {
        var resolve, reject;
        var promise = new g.Promise(function (res, rej) { resolve = res; reject = rej; });
        return { promise: promise, resolve: resolve, reject: reject };
      };
    }
  }

  if (typeof g.DOMException === 'undefined') {
    function DOMException(message, name) {
      this.name = name || 'Error';
      this.message = message || '';
      this.code = DOMException.codes[this.name] || 0;
    }
    DOMException.prototype = new Error();
    DOMException.prototype.constructor = DOMException;
    DOMException.prototype.toString = function () {
      return this.message ? this.name + ': ' + this.message : this.name;
    };
    DOMException.codes = {
      IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4,
      InvalidCharacterError: 5, NoModificationAllowedError: 7,
      NotFoundError: 8, NotSupportedError: 9, InvalidStateError: 11,
      SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14,
      InvalidAccessError: 15, TypeMismatchError: 17, SecurityError: 18,
      NetworkError: 19, AbortError: 20, URLMismatchError: 21,
      QuotaExceededError: 22, TimeoutError: 23, DataCloneError: 25
    };
    g.DOMException = DOMException;
  }

  if (typeof g.AbortSignal === 'undefined' || typeof g.AbortController === 'undefined') {
    var abortSignalStub = lazyCtor('compat-abort', 'AbortSignal');
    if (abortSignalStub) {
      abortSignalStub.abort = function () {
        loadLazy('compat-abort');
        return g.AbortSignal.abort.apply(g.AbortSignal, arguments);
      };
      abortSignalStub.timeout = function () {
        loadLazy('compat-abort');
        return g.AbortSignal.timeout.apply(g.AbortSignal, arguments);
      };
      abortSignalStub.any = function () {
        loadLazy('compat-abort');
        return g.AbortSignal.any.apply(g.AbortSignal, arguments);
      };
    }
    lazyCtor('compat-abort', 'AbortController');
  }

  if (typeof g.CSSStyleSheet === 'undefined') {
    var sheetStub = lazyCtor('compat-cssom', 'CSSStyleSheet');
    if (sheetStub && typeof Symbol === 'function' && Symbol.hasInstance) {
      Object.defineProperty(sheetStub, Symbol.hasInstance, {
        configurable: true,
        value: function (value) {
          loadLazy('compat-cssom');
          if (g.CSSStyleSheet === sheetStub || typeof g.CSSStyleSheet !== 'function') { return false; }
          return value instanceof g.CSSStyleSheet;
        }
      });
    }
    var lazyAdopted = {
      configurable: true,
      get: function () { loadLazy('compat-cssom'); return this.adoptedStyleSheets; },
      set: function (sheets) { loadLazy('compat-cssom'); this.adoptedStyleSheets = sheets; }
    };
    if (g.ShadowRoot && g.ShadowRoot.prototype) { Object.defineProperty(g.ShadowRoot.prototype, 'adoptedStyleSheets', lazyAdopted); }
    if (g.Document && g.Document.prototype) { Object.defineProperty(g.Document.prototype, 'adoptedStyleSheets', lazyAdopted); }
    onLazyLoad('compat-cssom', function () {
      if (g.ShadowRoot && g.ShadowRoot.prototype) { try { delete g.ShadowRoot.prototype.adoptedStyleSheets; } catch (_) {} }
      if (g.Document && g.Document.prototype) { try { delete g.Document.prototype.adoptedStyleSheets; } catch (_) {} }
    });
  }

  // CSSOM rule interfaces. Rules are native objects (or plain ones from the
  // constructable sheet above); each interface recognises a rule by its
  // `type`, the CSSRule constant it reports.
  if (typeof g.CSSRule === 'undefined') {
    var ruleTypes = {
      CSSRule: null, CSSStyleRule: 1, CSSImportRule: 3, CSSMediaRule: 4, CSSFontFaceRule: 5,
      CSSPageRule: 6, CSSKeyframesRule: 7, CSSKeyframeRule: 8, CSSNamespaceRule: 10,
      CSSSupportsRule: 12, CSSLayerBlockRule: 0, CSSContainerRule: 0
    };
    var ruleConstants = {
      STYLE_RULE: 1, CHARSET_RULE: 2, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5,
      PAGE_RULE: 6, KEYFRAMES_RULE: 7, KEYFRAME_RULE: 8, NAMESPACE_RULE: 10, SUPPORTS_RULE: 12
    };
    var isRule = function (value) {
      return value !== null && typeof value === 'object' && typeof value.type === 'number'
        && typeof value.cssText === 'string';
    };
    var CSSRule = function CSSRule() { throw new TypeError('Illegal constructor'); };
    for (var rcName in ruleConstants) {
      CSSRule[rcName] = ruleConstants[rcName];
      CSSRule.prototype[rcName] = ruleConstants[rcName];
    }
    Object.defineProperty(CSSRule, Symbol.hasInstance, { configurable: true, value: isRule });
    g.CSSRule = CSSRule;
    for (let name in ruleTypes) {
      if (name === 'CSSRule' || typeof g[name] !== 'undefined') { continue; }
      let type = ruleTypes[name];
      var Interface = function () { throw new TypeError('Illegal constructor'); };
      Object.defineProperty(Interface, 'name', { value: name });
      Interface.prototype = Object.create(CSSRule.prototype);
      Interface.prototype.constructor = Interface;
      Object.setPrototypeOf(Interface, CSSRule);
      Object.defineProperty(Interface, Symbol.hasInstance, {
        configurable: true,
        value: function (value) { return isRule(value) && type !== 0 && value.type === type; }
      });
      g[name] = Interface;
    }
  }
  if (typeof g.StyleSheet === 'undefined' && typeof g.CSSStyleSheet === 'function') {
    var styleSheetStub = lazyCtor('compat-cssom', 'StyleSheet');
    if (styleSheetStub && typeof Symbol === 'function' && Symbol.hasInstance) {
      Object.defineProperty(styleSheetStub, Symbol.hasInstance, {
        configurable: true,
        value: function (value) {
          loadLazy('compat-cssom');
          if (g.StyleSheet === styleSheetStub || typeof g.StyleSheet !== 'function') { return false; }
          return value instanceof g.StyleSheet;
        }
      });
    }
  }

  // UI Events interfaces. Events are native objects; each interface recognises
  // an event by its type, and constructing one makes a native Event of that type.
  if (typeof g.Event === 'function') {
    var eventFamilies = {
      UIEvent: /^(?:load|unload|abort|error|select|resize|scroll|focus|blur|focusin|focusout|click|dblclick|auxclick|contextmenu|mouse\w+|pointer\w+|wheel|key\w+|beforeinput|input|composition\w+|touch\w+|drag\w*|drop)$/,
      FocusEvent: /^(?:focus|blur|focusin|focusout)$/,
      MouseEvent: /^(?:click|dblclick|auxclick|contextmenu|mouse\w+|pointer\w+|wheel|drag\w*|drop)$/,
      PointerEvent: /^(?:pointer\w+|click|auxclick|contextmenu)$/,
      WheelEvent: /^wheel$/,
      DragEvent: /^(?:drag\w*|drop)$/,
      KeyboardEvent: /^key(?:down|up|press)$/,
      InputEvent: /^(?:beforeinput|input)$/,
      CompositionEvent: /^composition\w+$/,
      TouchEvent: /^touch\w+$/,
      SubmitEvent: /^submit$/,
      ClipboardEvent: /^(?:copy|cut|paste)$/,
      HashChangeEvent: /^hashchange$/,
      StorageEvent: /^storage$/,
      ErrorEvent: /^error$/,
      MessageEvent: /^(?:message|messageerror)$/,
      ProgressEvent: /^(?:loadstart|progress|load|loadend|abort|error|timeout)$/,
      AnimationEvent: /^animation\w+$/,
      TransitionEvent: /^transition\w+$/
    };
    var uiFamilies = {
      UIEvent: 1, FocusEvent: 1, MouseEvent: 1, PointerEvent: 1, WheelEvent: 1,
      DragEvent: 1, KeyboardEvent: 1, InputEvent: 1, CompositionEvent: 1, TouchEvent: 1
    };
    var NativeEvent = g.Event;
    if (NativeEvent.prototype && typeof NativeEvent.prototype.initEvent !== 'function') {
      NativeEvent.prototype.initEvent = function (type, bubbles, cancelable) {
        return this.initEvent(type, bubbles, cancelable);
      };
    }
    for (let name in eventFamilies) {
      if (typeof g[name] !== 'undefined') { continue; }
      let family = eventFamilies[name];
      let isUiFamily = uiFamilies[name] === 1;
      var Interface = function (type, init) {
        if (arguments.length < 1) { throw new TypeError("Failed to construct '" + name + "': 1 argument required"); }
        if (isUiFamily && (init == null || typeof init.detail !== 'number')) {
          var patched = {};
          if (init != null && typeof init === 'object') {
            var keys = Object.keys(init);
            for (var i = 0; i < keys.length; i++) { patched[keys[i]] = init[keys[i]]; }
          }
          patched.detail = 0;
          return new NativeEvent(type, patched);
        }
        return new NativeEvent(type, init);
      };
      Object.defineProperty(Interface, 'name', { value: name });
      var parentProto = (name === 'MouseEvent' && g.UIEvent && g.UIEvent.prototype)
        || ((name === 'PointerEvent' || name === 'WheelEvent' || name === 'DragEvent') && g.MouseEvent && g.MouseEvent.prototype)
        || (isUiFamily && name !== 'UIEvent' && g.UIEvent && g.UIEvent.prototype)
        || NativeEvent.prototype
        || Object.prototype;
      Interface.prototype = Object.create(parentProto);
      Interface.prototype.constructor = Interface;
      if (name === 'UIEvent') {
        Interface.prototype.initUIEvent = function (type, bubbles, cancelable, view, detail) {
          return this.initUIEvent(type, bubbles, cancelable, view, detail);
        };
      }
      if (name === 'MouseEvent') {
        Interface.prototype.initMouseEvent = function (type, bubbles, cancelable, view, detail, screenX, screenY, clientX, clientY, ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget) {
          return this.initMouseEvent(type, bubbles, cancelable, view, detail, screenX, screenY, clientX, clientY, ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget);
        };
        Interface.prototype.getModifierState = function (key) {
          return this.getModifierState(key);
        };
      }
      if (name === 'KeyboardEvent') {
        Interface.prototype.getModifierState = function (key) {
          return this.getModifierState(key);
        };
        var keyLocs = { DOM_KEY_LOCATION_STANDARD: 0, DOM_KEY_LOCATION_LEFT: 1, DOM_KEY_LOCATION_RIGHT: 2, DOM_KEY_LOCATION_NUMPAD: 3 };
        for (var kl in keyLocs) {
          Interface[kl] = keyLocs[kl];
          Interface.prototype[kl] = keyLocs[kl];
        }
      }
      Object.defineProperty(Interface, Symbol.hasInstance, {
        configurable: true,
        value: function (value) {
          return value !== null && typeof value === 'object' && typeof value.type === 'string'
            && typeof value.preventDefault === 'function' && family.test(value.type);
        }
      });
      g[name] = Interface;
    }
  }

  if (typeof g.DOMParser === 'undefined') {
    lazyCtor('compat-dom-parser', 'DOMParser');
    if (g.Document && g.Document.prototype && g.document && !('implementation' in g.document)) {
      Object.defineProperty(g.Document.prototype, 'implementation', {
        configurable: true,
        get: function () {
          loadLazy('compat-dom-parser');
          return this.implementation;
        }
      });
      onLazyLoad('compat-dom-parser', function () {
        try { delete g.Document.prototype.implementation; } catch (_) {}
      });
    }
  }
  lazyCtor('compat-dom-parser', 'XMLSerializer');

  // DOMTokenList: the engine's token lists answer add/remove/toggle/contains/
  // item/replace/value/length and look other keys up on this prototype.
  if (typeof g.DOMTokenList === 'undefined') {
    function DOMTokenList() { throw new TypeError('Illegal constructor'); }
    var tokensOf = function (list) {
      var out = [];
      for (var i = 0; i < list.length; i++) out.push(list.item(i));
      return out;
    };
    DOMTokenList.prototype.values = function () { return tokensOf(this)[Symbol.iterator](); };
    DOMTokenList.prototype.keys = function () { return tokensOf(this).keys(); };
    DOMTokenList.prototype.entries = function () { return tokensOf(this).entries(); };
    DOMTokenList.prototype.forEach = function (callback, thisArg) {
      var tokens = tokensOf(this);
      for (var i = 0; i < tokens.length; i++) callback.call(thisArg, tokens[i], i, this);
    };
    DOMTokenList.prototype.toString = function () { return this.value; };
    // classList has no supported-token set, as in browsers.
    DOMTokenList.prototype.supports = function () {
      throw new TypeError("DOMTokenList has no supported tokens.");
    };
    define('DOMTokenList', DOMTokenList);
  }

  // Standard Node/Element/Document methods the engine does not provide,
  // over the ones it does. HTML documents ignore namespaces for attributes
  // with no namespace, which is what pages pass.
  var addMethod = function (proto, name, fn) {
    if (proto && typeof proto[name] !== 'function') {
      Object.defineProperty(proto, name, { configurable: true, writable: true, value: fn });
    }
  };
  if (g.Node && g.Node.prototype) {
    var NP = g.Node.prototype;
    addMethod(NP, 'hasChildNodes', function () { return this.firstChild != null; });
    addMethod(NP, 'normalize', function () {
      var child = this.firstChild;
      while (child) {
        var next = child.nextSibling;
        if (child.nodeType === 3) {
          if (child.nodeValue === '') { this.removeChild(child); }
          else {
            while (next && next.nodeType === 3) {
              child.nodeValue += next.nodeValue;
              var gone = next; next = next.nextSibling; this.removeChild(gone);
            }
          }
        } else if (child.nodeType === 1) { child.normalize(); }
        child = next;
      }
    });
    addMethod(NP, 'lookupNamespaceURI', function (prefix) {
      if (prefix == null || prefix === '') return this.nodeType === 1 ? (this.namespaceURI || 'http://www.w3.org/1999/xhtml') : null;
      if (prefix === 'xml') return 'http://www.w3.org/XML/1998/namespace';
      if (prefix === 'xmlns') return 'http://www.w3.org/2000/xmlns/';
      return null;
    });
  }
  if (g.Element && g.Element.prototype) {
    var EP = g.Element.prototype;
    addMethod(EP, 'getAttributeNS', function (ns, name) { return this.getAttribute(name); });
    addMethod(EP, 'setAttributeNS', function (ns, name, value) { return this.setAttribute(String(name), value); });
    addMethod(EP, 'removeAttributeNS', function (ns, name) { return this.removeAttribute(name); });
    addMethod(EP, 'hasAttributeNS', function (ns, name) { return this.hasAttribute(name); });
    addMethod(EP, 'getAttributeNode', function (name) {
      if (!this.hasAttribute(name)) return null;
      var owner = this, key = String(name).toLowerCase();
      var attr = { nodeType: 2, name: key, localName: key, prefix: null, namespaceURI: null, ownerElement: owner, specified: true };
      Object.defineProperty(attr, 'value', {
        enumerable: true,
        get: function () { return owner.getAttribute(key); },
        set: function (value) { owner.setAttribute(key, value); }
      });
      Object.defineProperty(attr, 'nodeValue', { get: function () { return owner.getAttribute(key); } });
      Object.defineProperty(attr, 'textContent', { get: function () { return owner.getAttribute(key); } });
      Object.defineProperty(attr, 'nodeName', { value: key });
      return attr;
    });
    addMethod(EP, 'getElementsByTagNameNS', function (ns, name) { return this.getElementsByTagName(name); });
    addMethod(EP, 'insertAdjacentElement', function (where, element) {
      switch (String(where).toLowerCase()) {
        case 'beforebegin': if (!this.parentNode) return null; this.parentNode.insertBefore(element, this); return element;
        case 'afterbegin': this.insertBefore(element, this.firstChild); return element;
        case 'beforeend': this.appendChild(element); return element;
        case 'afterend': if (!this.parentNode) return null; this.parentNode.insertBefore(element, this.nextSibling); return element;
        default: throw new SyntaxError("Failed to execute 'insertAdjacentElement': invalid position " + where);
      }
    });
    addMethod(EP, 'insertAdjacentText', function (where, text) {
      this.insertAdjacentElement(where, document.createTextNode(String(text)));
    });
    addMethod(EP, 'checkVisibility', function () {
      for (var node = this; node && node.nodeType === 1; node = node.parentElement) {
        var style = g.getComputedStyle ? g.getComputedStyle(node) : null;
        if (style && style.display === 'none') return false;
      }
      return this.isConnected !== false;
    });
  }
  if (g.Document && g.Document.prototype) {
    addMethod(g.Document.prototype, 'getElementsByName', function (name) {
      return this.querySelectorAll('[name="' + String(name).replace(/["\\]/g, '\\$&') + '"]');
    });
  }

  if (typeof g.NodeFilter === 'undefined') {
    var nodeFilter = {
      FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
      SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_ATTRIBUTE: 2,
      SHOW_TEXT: 4, SHOW_CDATA_SECTION: 8, SHOW_ENTITY_REFERENCE: 16,
      SHOW_ENTITY: 32, SHOW_PROCESSING_INSTRUCTION: 64, SHOW_COMMENT: 128,
      SHOW_DOCUMENT: 256, SHOW_DOCUMENT_TYPE: 512,
      SHOW_DOCUMENT_FRAGMENT: 1024, SHOW_NOTATION: 2048
    };
    if (typeof Object.freeze === 'function') { Object.freeze(nodeFilter); }
    g.NodeFilter = nodeFilter;
  }

  lazyCtor('compat-traversal', 'TreeWalker');
  lazyCtor('compat-traversal', 'NodeIterator');
  (function () {
    var createTW = function (root, whatToShow, filter) {
      loadLazy('compat-traversal');
      return new g.TreeWalker(root, whatToShow, filter);
    };
    var createNI = function (root, whatToShow, filter) {
      loadLazy('compat-traversal');
      return new g.NodeIterator(root, whatToShow, filter);
    };
    var targets = [];
    if (g.Document && g.Document.prototype) { targets.push(g.Document.prototype); }
    if (g.document) { targets.push(g.document); }
    for (var t = 0; t < targets.length; t++) {
      try {
        if (typeof targets[t].createTreeWalker !== 'function') {
          targets[t].createTreeWalker = createTW;
          trackStub('compat-traversal', targets[t], 'createTreeWalker', createTW, false);
        }
        if (typeof targets[t].createNodeIterator !== 'function') {
          targets[t].createNodeIterator = createNI;
          trackStub('compat-traversal', targets[t], 'createNodeIterator', createNI, false);
        }
      } catch (error) {}
    }
  })();

  if (typeof g.matchMedia === 'undefined') {
    function splitMediaClauses(text) {
      var clauses = [], start = 0;
      for (var i = 1; i < text.length - 2; i++) {
        if (text.charAt(i) === 'a' && text.charAt(i + 1) === 'n' && text.charAt(i + 2) === 'd' &&
            text.charAt(i - 1) <= ' ' && text.charAt(i + 3) <= ' ') {
          clauses.push(text.substring(start, i).trim());
          start = i + 3;
          i += 2;
        }
      }
      clauses.push(text.substring(start).trim());
      return clauses;
    }
    function mediaFeature(clause) {
      var colon = clause.indexOf(':');
      if (colon < 0) { return null; }
      var name = clause.substring(0, colon).trim(), value = clause.substring(colon + 1).trim();
      var raw = value;
      var unit = '';
      if (value.length >= 3 && value.substring(value.length - 3) === 'rem') {
        unit = 'rem'; value = value.substring(0, value.length - 3).trim();
      } else if (value.length >= 2 && value.substring(value.length - 2) === 'px') {
        unit = 'px'; value = value.substring(0, value.length - 2).trim();
      } else if (value.length >= 2 && value.substring(value.length - 2) === 'em') {
        unit = 'em'; value = value.substring(0, value.length - 2).trim();
      }
      var number = Number(value);
      return { name: name, value: number, raw: raw, unit: unit, valid: value !== '' && Number.isFinite(number) };
    }
    function mediaMatchesSingle(query) {
      var text = String(query).trim().toLowerCase();
      if (!text) { return false; }
      var width = Number(g.innerWidth) || 0, height = Number(g.innerHeight) || 0;
      var clauses = splitMediaClauses(text), supported = true, matches = true;
      for (var i = 0; i < clauses.length; i++) {
        var clause = clauses[i].trim();
        while (clause.charAt(0) === '(') { clause = clause.substring(1).trim(); }
        while (clause.charAt(clause.length - 1) === ')') { clause = clause.substring(0, clause.length - 1).trim(); }
        if (!clause || clause === 'all' || clause === 'screen') { continue; }
        if (clause === 'not all' || clause === 'print' || clause === 'speech') { matches = false; continue; }
        var feature = mediaFeature(clause), name = feature && feature.name;
        if (feature && feature.valid && (name === 'min-width' || name === 'max-width' || name === 'min-height' || name === 'max-height' || name === 'width' || name === 'height')) {
          var dimension = name.indexOf('width') >= 0 ? width : height;
          var limit = feature.value * (feature.unit === 'em' || feature.unit === 'rem' ? 16 : 1);
          if (name.indexOf('min-') === 0) { matches = matches && dimension >= limit; }
          else if (name.indexOf('max-') === 0) { matches = matches && dimension <= limit; }
          else { matches = matches && dimension === limit; }
          continue;
        }
        if (feature && name === 'orientation' && (feature.raw === 'portrait' || feature.raw === 'landscape')) {
          matches = matches && (feature.raw === 'portrait' ? height >= width : width > height);
          continue;
        }
        if (clause === 'prefers-reduced-motion: no-preference' || clause === 'prefers-color-scheme: light') { continue; }
        if (clause === 'prefers-reduced-motion: reduce' || clause === 'prefers-color-scheme: dark' ||
            clause === 'hover: none' || clause === 'pointer: none') { matches = false; continue; }
        supported = false;
      }
      return supported && matches;
    }
    function mediaMatches(query) {
      var text = String(query), depth = 0, start = 0;
      for (var i = 0; i < text.length; i++) {
        if (text.charAt(i) === '(') { depth++; }
        else if (text.charAt(i) === ')' && depth > 0) { depth--; }
        else if (text.charAt(i) === ',' && depth === 0) {
          if (mediaMatchesSingle(text.substring(start, i))) { return true; }
          start = i + 1;
        }
      }
      return mediaMatchesSingle(text.substring(start));
    }
    var mediaLists = [];
    function updateMediaLists() {
      for (var i = 0; i < mediaLists.length; i++) {
        var list = mediaLists[i], matches = mediaMatches(list.media);
        if (matches === list.matches) { continue; }
        list.matches = matches;
        var event = { type: 'change', matches: matches, media: list.media, target: list, currentTarget: list };
        var listeners = list._listeners.slice();
        for (var j = 0; j < listeners.length; j++) {
          var listener = listeners[j];
          if (typeof listener === 'function') { listener.call(list, event); }
          else if (listener && typeof listener.handleEvent === 'function') { listener.handleEvent(event); }
        }
        if (typeof list.onchange === 'function') { list.onchange.call(list, event); }
      }
    }
    if (g.addEventListener) { g.addEventListener('resize', updateMediaLists); }
    g.matchMedia = function (query) {
      var media = String(query);
      var list = {
        matches: mediaMatches(media), media: media, onchange: null, _listeners: [],
        addListener: function (listener) {
          if (typeof listener === 'function' && this._listeners.indexOf(listener) < 0) { this._listeners.push(listener); }
        },
        removeListener: function (listener) {
          var index = this._listeners.indexOf(listener);
          if (index >= 0) { this._listeners.splice(index, 1); }
        },
        addEventListener: function (type, listener) {
          if (type === 'change') { this.addListener(listener); }
        },
        removeEventListener: function (type, listener) {
          if (type === 'change') { this.removeListener(listener); }
        },
        dispatchEvent: function (event) {
          if (!event || event.type !== 'change') { return true; }
          var listeners = this._listeners.slice();
          for (var i = 0; i < listeners.length; i++) {
            var listener = listeners[i];
            if (typeof listener === 'function') { listener.call(this, event); }
            else if (listener && typeof listener.handleEvent === 'function') { listener.handleEvent(event); }
          }
          if (typeof this.onchange === 'function') { this.onchange.call(this, event); }
          return true;
        }
      };
      mediaLists.push(list);
      return list;
    };
  }

  if (typeof g.CSS === 'undefined') { g.CSS = {}; }
  if (typeof g.CSS.supports !== 'function') {
    // Ask the document's style engine whether it accepts the declaration.
    // Compound conditions (and/or/not/selector()) are not parsed and report false.
    var cssDeclarationSupported = function (property, value) {
      property = String(property).trim();
      value = String(value).trim();
      if (property === '' || value === '') { return false; }
      if (property.indexOf('--') === 0) { return true; }
      var doc = g.document;
      var probe = doc && typeof doc.createElement === 'function' ? doc.createElement('div') : null;
      var style = probe && probe.style;
      if (!style || typeof style.setProperty !== 'function' || typeof style.getPropertyValue !== 'function') { return false; }
      try { style.setProperty(property, value); } catch (_) { return false; }
      return String(style.getPropertyValue(property)) !== '';
    };
    g.CSS.supports = function (property, value) {
      if (arguments.length === 1) {
        var condition = String(property).trim();
        if (/^(not\s|selector\()/i.test(condition) || /\)\s*(and|or)\s*\(/i.test(condition)) { return false; }
        if (condition.charAt(0) === '(' && condition.charAt(condition.length - 1) === ')') {
          condition = condition.substring(1, condition.length - 1).trim();
        }
        var colon = condition.indexOf(':');
        return colon > 0 && cssDeclarationSupported(condition.substring(0, colon), condition.substring(colon + 1));
      }
      return cssDeclarationSupported(property, value);
    };
  }

  lazyCtor('compat-observers', 'ResizeObserver');
  lazyCtor('compat-observers', 'IntersectionObserver');

  function viewportScrollPosition(axis) {
    var document = g.document;
    if (!document) { return 0; }
    var root = document.scrollingElement ||
      (document.compatMode === 'BackCompat' ? document.body : document.documentElement) ||
      document.documentElement || document.body;
    var position = Number(root && root[axis]);
    return Number.isFinite(position) ? position : 0;
  }
  var missingScrollX = typeof g.scrollX === 'undefined';
  var missingScrollY = typeof g.scrollY === 'undefined';
  var missingPageXOffset = typeof g.pageXOffset === 'undefined';
  var missingPageYOffset = typeof g.pageYOffset === 'undefined';
  if (missingScrollX || missingScrollY || missingPageXOffset || missingPageYOffset) {
    function updateViewportScrollOffsets() {
      var x = viewportScrollPosition('scrollLeft'), y = viewportScrollPosition('scrollTop');
      if (missingScrollX) { g.scrollX = x; }
      if (missingScrollY) { g.scrollY = y; }
      if (missingPageXOffset) { g.pageXOffset = x; }
      if (missingPageYOffset) { g.pageYOffset = y; }
    }
    updateViewportScrollOffsets();
    var scrollDocument = g.document;
    var scrollTargets = [g, scrollDocument, scrollDocument && scrollDocument.documentElement, scrollDocument && scrollDocument.body];
    for (var scrollTargetIndex = 0; scrollTargetIndex < scrollTargets.length; scrollTargetIndex++) {
      var scrollTarget = scrollTargets[scrollTargetIndex];
      if (scrollTarget && typeof scrollTarget.addEventListener === 'function') {
        scrollTarget.addEventListener('scroll', updateViewportScrollOffsets);
      }
    }
  }

  lazyCtor('compat-path2d', 'Path2D');
  lazyCtor('compat-streams', 'ReadableStream');
  lazyCtor('compat-streams', 'WritableStream');
  lazyCtor('compat-streams', 'TransformStream');
  lazyFn('compat-legacy-uri', 'escape');
  lazyFn('compat-legacy-uri', 'unescape');

  if (typeof g.atob === 'undefined' || typeof g.btoa === 'undefined') {
    // Native codecs: a page can decode megabytes of base64 (embedded WebAssembly),
    // which a JS character loop cannot do in reasonable time.
    if (typeof __chuzzAtob === 'function' && typeof __chuzzBtoa === 'function') {
      define('atob', function atob(value) {
        var decoded = __chuzzAtob(String(value));
        if (decoded === null) { throw new g.DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError'); }
        return decoded;
      });
      define('btoa', function btoa(value) {
        var encoded = __chuzzBtoa(String(value));
        if (encoded === null) { throw new g.DOMException('The string contains characters outside of the Latin1 range.', 'InvalidCharacterError'); }
        return encoded;
      });
    } else {
      loadLazy('compat-es-fallback');
    }
  }

  if (typeof __chuzzEncodeUtf8 === 'function') {
    lazyCtor('compat-binary', 'TextEncoder');
    lazyCtor('compat-binary', 'Blob');
  }
  if (typeof __chuzzDecodeUtf8 === 'function') {
    lazyCtor('compat-binary', 'TextDecoder');
  }

  if (g.URL && typeof g.URL.createObjectURL === 'undefined' && typeof g.btoa === 'function') {
    g.URL.createObjectURL = function (blob) {
      if (!blob || !blob._bytes) { throw new TypeError('createObjectURL requires a Blob'); }
      var binary = '';
      for (var i = 0; i < blob._bytes.length; i++) { binary += String.fromCharCode(blob._bytes[i]); }
      return 'data:' + (blob.type || 'application/octet-stream') + ';base64,' + g.btoa(binary);
    };
    g.URL.revokeObjectURL = function () {};
  }
  lazyCtor('compat-message-channel', 'MessageChannel');

  // Image is deliberately left to the native DOM. A timer-only replacement
  // would report successful loads for missing or undecodable resources.

  (function () {
    if (!g.Intl && typeof __chuzzFormatDecimal === 'function') {
      var nfStub = function (locales, options) {
        loadLazy('compat-intl');
        var C = g.Intl && g.Intl.NumberFormat;
        if (typeof C !== 'function' || C === nfStub) { throw new TypeError('Intl.NumberFormat is unavailable'); }
        if (new.target) { return Reflect.construct(C, arguments, new.target); }
        return C.apply(this, arguments);
      };
      g.Intl = { NumberFormat: nfStub };
    }
    var registry = g.customElements || {};
    var nativeDefine = registry.define, nativeGet = registry.get;
    try {
      var installCE = function () {
        g.__chuzzNativeCE = { registry: registry, define: nativeDefine, get: nativeGet };
        loadLazy('compat-custom-elements');
        delete g.__chuzzNativeCE;
      };
      registry.define = function (name, constructor) { installCE(); return registry.define(name, constructor); };
      registry.whenDefined = function (name) { installCE(); return registry.whenDefined(name); };
      if (typeof registry.get !== 'function') { registry.get = function (name) { installCE(); return registry.get(name); }; }
      if (typeof registry.upgrade !== 'function') { registry.upgrade = function () {}; }
      g.customElements = registry;
    } catch (error) { /* A native registry may be read-only; leave its APIs intact. */ }
  })();

  if (typeof g.HTMLMediaElement === 'undefined') {
    g.HTMLMediaElement = {
      HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2,
      HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4,
      NETWORK_EMPTY: 0, NETWORK_IDLE: 1, NETWORK_LOADING: 2, NETWORK_NO_SOURCE: 3
    };
  }

  if (typeof g.VTTCue === 'undefined') {
    g.VTTCue = function VTTCue(startTime, endTime, text) {
      this.startTime = Number(startTime) || 0;
      this.endTime = Number(endTime) || 0;
      this.text = String(text == null ? '' : text);
      this.id = '';
      this.pauseOnExit = false;
      this.vertical = '';
      this.snapToLines = true;
      this.line = 'auto';
      this.position = 'auto';
      this.size = 100;
      this.align = 'center';
    };
  }

  if (typeof g.HTMLVideoElement !== 'undefined' && g.HTMLVideoElement.prototype) {
    if (typeof g.HTMLVideoElement.prototype.requestVideoFrameCallback !== 'function') {
      g.HTMLVideoElement.prototype.requestVideoFrameCallback = function (cb) {
        var self = this;
        return g.requestAnimationFrame(function (now) {
          cb(now, {
            presentationTime: now,
            expectedDisplayTime: now,
            width: self.videoWidth || 0,
            height: self.videoHeight || 0,
            mediaTime: self.currentTime || 0,
            presentedFrames: 0,
            processingDuration: 0
          });
        });
      };
      g.HTMLVideoElement.prototype.cancelVideoFrameCallback = function (id) {
        g.cancelAnimationFrame(id);
      };
    }
  }

  if (typeof g.navigator !== 'undefined' && typeof g.navigator.mediaCapabilities === 'undefined') {
    g.navigator.mediaCapabilities = {
      decodingInfo: function (config) {
        var hasMse = typeof g.MediaSource !== 'undefined' && typeof g.MediaSource.isTypeSupported === 'function';
        var videoCt = config && config.video && config.video.contentType;
        var audioCt = config && config.audio && config.audio.contentType;
        var supported = hasMse && (Boolean(videoCt) || Boolean(audioCt));
        if (supported && videoCt) { supported = g.MediaSource.isTypeSupported(videoCt); }
        if (supported && audioCt) { supported = g.MediaSource.isTypeSupported(audioCt); }
        return g.Promise.resolve({ supported: supported, smooth: supported, powerEfficient: false });
      }
    };
  }

})(globalThis);"#;

const SCHEDULING: &str = r#"(function (g) {
  'use strict';
  if (typeof g.setInterval === 'undefined') {
    var intervals = Object.create(null), intervalId = 1;
    g.setInterval = function (callback, delay) {
      if (typeof callback !== 'function') { throw new DOMException('Interval callback must be callable', 'TypeError'); }
      var id = intervalId++, args = Array.from(arguments).slice(2);
      var state = { active: true, timer: 0 }; intervals[id] = state;
      var period = Math.max(4, Number(delay) || 0);
      function tick() {
        if (!state.active) { return; }
        state.timer = setTimeout(tick, period);
        callback.apply(g, args);
      }
      state.timer = setTimeout(tick, period);
      return id;
    };
    g.clearInterval = function (id) {
      var state = intervals[id];
      if (state) { state.active = false; clearTimeout(state.timer); intervals[id] = null; }
    };
  }
  if (typeof g.requestAnimationFrame === 'function' && typeof __chuzzMonotonicNow === 'function') {
    // rAF timestamps are performance.now() values taken at the start of the frame, the same for every callback of
    // that frame; the host scheduler passes a frame counter time instead.
    var nativeFrame = g.requestAnimationFrame, frameTick = null, frameNow = 0;
    g.requestAnimationFrame = function requestAnimationFrame(callback) {
      if (typeof callback !== 'function') { return nativeFrame(callback); }
      return nativeFrame(function (tick) {
        if (tick !== frameTick) { frameTick = tick; frameNow = __chuzzMonotonicNow(); }
        return callback(frameNow);
      });
    };
  }
  if (typeof g.performance === 'undefined') {
    var entries = [], cachedListing = null;
    var profileMark = typeof __chuzzProfileMark === 'function' ? __chuzzProfileMark : null;
    function add(entry) {
      if (profileMark) { profileMark(entry.name, entry.startTime, entry.startTime + entry.duration); }
      cachedListing = null;
      entries.push(entry); return entry;
    }
    // PerformanceTiming attribute names are valid marks; the page starts at time 0.
    var TIMING = ['navigationStart', 'unloadEventStart', 'unloadEventEnd', 'redirectStart', 'redirectEnd', 'fetchStart',
      'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart',
      'responseStart', 'responseEnd', 'domLoading', 'domInteractive', 'domContentLoadedEventStart',
      'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'];
    function find(name) {
      for (var i = entries.length - 1; i >= 0; i--) { if (entries[i].name === name && entries[i].entryType === 'mark') { return entries[i].startTime; } }
      if (TIMING.indexOf(name) >= 0) { return 0; }
      throw new DOMException('Unknown performance mark', 'SyntaxError');
    }
    function point(value) { return typeof value === 'number' ? value : find(String(value)); }
    // Resource Timing: the native host queues completed network loads and the buffer keeps the first
    // resourceLimit of them until the page clears it.
    var resources = [], resourceLimit = 250;
    var pullResources = typeof __chuzzResourceTimings === 'function' ? __chuzzResourceTimings : null;
    function collect() {
      if (!pullResources) { return; }
      var fresh = pullResources();
      if (fresh.length > 0 && resources.length < resourceLimit) { cachedListing = null; }
      for (var i = 0; i < fresh.length && resources.length < resourceLimit; i++) {
        var item = fresh[i];
        resources.push({
          name: item.name, entryType: 'resource', startTime: item.startTime, duration: item.responseEnd - item.startTime,
          initiatorType: item.initiatorType, nextHopProtocol: item.nextHopProtocol, fetchStart: item.startTime,
          responseEnd: item.responseEnd, transferSize: item.size, encodedBodySize: item.size, decodedBodySize: item.size
        });
      }
    }
    // Every entry ordered by startTime; equal times keep their insertion order.
    function listing() {
      collect();
      if (!cachedListing) {
        var ordered = entries.concat(resources).map(function (entry, index) { return { entry: entry, index: index }; });
        ordered.sort(function (a, b) { return (a.entry.startTime - b.entry.startTime) || (a.index - b.index); });
        cachedListing = ordered.map(function (item) { return item.entry; });
      }
      return cachedListing.slice();
    }
    var originMs = Math.round(__chuzzTimeOrigin());
    var timingObj = {
      navigationStart: originMs, unloadEventStart: 0, unloadEventEnd: 0,
      redirectStart: 0, redirectEnd: 0, fetchStart: originMs,
      domainLookupStart: originMs, domainLookupEnd: originMs,
      connectStart: originMs, connectEnd: originMs, secureConnectionStart: originMs,
      requestStart: originMs, responseStart: originMs, responseEnd: originMs,
      domLoading: originMs, domInteractive: originMs,
      domContentLoadedEventStart: originMs, domContentLoadedEventEnd: originMs,
      domComplete: originMs, loadEventStart: originMs, loadEventEnd: originMs
    };
    g.performance = {
      timeOrigin: __chuzzTimeOrigin(), now: __chuzzMonotonicNow,
      timing: timingObj,
      navigation: { type: 0, redirectCount: 0 },
      mark: function (name, options) { return add({ name: String(name), entryType: 'mark', startTime: options && options.startTime !== undefined ? Number(options.startTime) : __chuzzMonotonicNow(), duration: 0, detail: options && options.detail !== undefined ? options.detail : null }); },
      measure: function (name, start, end) {
        var detail = null;
        if (start !== null && typeof start === 'object') {
          var options = start; detail = options.detail !== undefined ? options.detail : null;
          var begin = options.start !== undefined ? point(options.start) : undefined;
          var finish = options.end !== undefined ? point(options.end) : undefined;
          if (begin === undefined && finish !== undefined && options.duration !== undefined) { begin = finish - Number(options.duration); }
          if (finish === undefined && begin !== undefined && options.duration !== undefined) { finish = begin + Number(options.duration); }
          start = begin === undefined ? 0 : begin; end = finish;
        }
        var from = start === undefined ? 0 : point(start); var to = end === undefined ? __chuzzMonotonicNow() : point(end);
        return add({ name: String(name), entryType: 'measure', startTime: from, duration: to - from, detail: detail });
      },
      getEntries: function () { return listing(); },
      getEntriesByType: function (type) { return listing().filter(function (entry) { return entry.entryType === type; }); },
      getEntriesByName: function (name, type) { return listing().filter(function (entry) { return entry.name === name && (type === undefined || entry.entryType === type); }); },
      clearResourceTimings: function () { collect(); resources = []; cachedListing = null; },
      setResourceTimingBufferSize: function (size) {
        if (arguments.length === 0) { throw new TypeError('setResourceTimingBufferSize requires a size'); }
        resourceLimit = Math.min(Number(size) >>> 0, 65536);
      },
      clearMarks: function (name) { cachedListing = null; entries = entries.filter(function (entry) { return entry.entryType !== 'mark' || (name !== undefined && entry.name !== String(name)); }); },
      clearMeasures: function (name) { cachedListing = null; entries = entries.filter(function (entry) { return entry.entryType !== 'measure' || (name !== undefined && entry.name !== String(name)); }); }
    };
  }
  if (typeof g.PerformanceObserver === 'undefined') {
    function PerformanceObserver(callback) {
      if (!(this instanceof PerformanceObserver)) { throw new TypeError("Failed to construct 'PerformanceObserver': use new"); }
      if (typeof callback !== 'function') { throw new TypeError('Observer callback must be callable'); }
      this._callback = callback;
      this._options = null;
    }
    PerformanceObserver.supportedEntryTypes = Object.freeze([]);
    PerformanceObserver.prototype.observe = function (options) {
      if (options === null || typeof options !== 'object') { throw new TypeError('PerformanceObserver.observe requires an options object'); }
      if (!Array.isArray(options.entryTypes) && typeof options.type !== 'string') { throw new TypeError('PerformanceObserver.observe requires entryTypes or type'); }
      this._options = options;
    };
    PerformanceObserver.prototype.disconnect = function () { this._options = null; };
    PerformanceObserver.prototype.takeRecords = function () { return []; };
    g.PerformanceObserver = PerformanceObserver;
  }
  if (typeof g.requestIdleCallback === 'undefined') {
    g.requestIdleCallback = function (callback, options) {
      var requested = performance.now(), timeout = options && options.timeout;
      return setTimeout(function () {
        var started = performance.now();
        callback({ didTimeout: timeout !== undefined && started - requested >= Number(timeout), timeRemaining: function () { return Math.max(0, 50 - (performance.now() - started)); } });
      }, 1);
    };
    g.cancelIdleCallback = clearTimeout;
  }
  if (typeof g.scheduler === 'undefined') {
    g.scheduler = {
      yield: function () {
        return new g.Promise(function (resolve) { setTimeout(resolve, 0); });
      }
    };
  } else if (typeof g.scheduler.yield !== 'function') {
    g.scheduler.yield = function () {
      return new g.Promise(function (resolve) { setTimeout(resolve, 0); });
    };
  }
  if (typeof g.ReportingObserver === 'undefined') {
    function ReportingObserver(callback, options) {
      if (!(this instanceof ReportingObserver)) { throw new TypeError("Failed to construct 'ReportingObserver': use new"); }
      if (typeof callback !== 'function') { throw new TypeError('Observer callback must be callable'); }
      this._callback = callback;
      this._options = options || {};
    }
    ReportingObserver.prototype.observe = function () {};
    ReportingObserver.prototype.disconnect = function () {};
    ReportingObserver.prototype.takeRecords = function () { return []; };
    g.ReportingObserver = ReportingObserver;
  }
  if (g.navigator) {
    function makeArrayLike() {
      var array = [];
      array.item = function(i){return this[i]||null;};
      array.namedItem = function(n){return null;};
      array.refresh = function(){};
      return array;
    }
    if (typeof g.navigator.plugins === 'undefined') g.navigator.plugins = makeArrayLike();
    if (typeof g.navigator.mimeTypes === 'undefined') g.navigator.mimeTypes = makeArrayLike();
  }
  if (g.navigator && typeof g.navigator.sendBeacon === 'undefined') {
    g.navigator.sendBeacon = function (url, data) {
      try {
        var resolved = new URL(String(url), location.href).href;
        var body = data == null ? null : typeof data === 'string' ? __chuzzEncodeUtf8(data) : __chuzzCopyBytes(data._bytes || data);
        __chuzzNetAsync({ url: resolved, method: 'POST', headers: [], body: body, credentials: 'include', initiator: 'beacon' }, function () {});
        return true;
      } catch (error) { return false; }
    };
  }
})(globalThis);"#;

const CRYPTO: &str = r#"(function (g) {
  'use strict';
  if (typeof g.crypto === 'undefined') { g.crypto = {}; }
  if (typeof g.crypto.getRandomValues === 'undefined' && typeof __chuzzRandomBytes === 'function') {
    g.crypto.getRandomValues = function (view) {
      if (!ArrayBuffer.isView(view) || view instanceof DataView ||
          (typeof Float32Array === 'function' && view instanceof Float32Array) ||
          (typeof Float64Array === 'function' && view instanceof Float64Array)) {
        throw new DOMException('The argument must be an integer typed array', 'TypeMismatchError');
      }
      if (view.byteLength > 65536) {
        throw new DOMException('The requested byte length exceeds 65,536', 'QuotaExceededError');
      }
      new Uint8Array(view.buffer, view.byteOffset, view.byteLength).set(__chuzzRandomBytes(view.byteLength));
      return view;
    };
  }
  if (typeof g.crypto.randomUUID === 'undefined' && typeof __chuzzRandomBytes === 'function') {
    g.crypto.randomUUID = function () {
      var bytes = __chuzzRandomBytes(16);
      bytes[6] = (bytes[6] & 15) | 64;
      bytes[8] = (bytes[8] & 63) | 128;
      var hex = [], digits = '0123456789abcdef';
      for (var i = 0; i < bytes.length; i++) {
        hex.push(digits.charAt(bytes[i] >> 4) + digits.charAt(bytes[i] & 15));
      }
      return hex.slice(0, 4).join('') + '-' + hex.slice(4, 6).join('') + '-' +
        hex.slice(6, 8).join('') + '-' + hex.slice(8, 10).join('') + '-' + hex.slice(10).join('');
    };
  }
  if (typeof g.crypto.subtle === 'undefined') { g.crypto.subtle = {}; }
  if (typeof g.crypto.subtle.digest === 'undefined' && typeof __chuzzDigest === 'function') {
    g.crypto.subtle.digest = function (algorithm, data) {
      var name = typeof algorithm === 'string' ? algorithm : algorithm && algorithm.name;
      var bytes = data instanceof ArrayBuffer ? new Uint8Array(data) :
        ArrayBuffer.isView(data) ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength) : null;
      if (!bytes) { return Promise.reject(new TypeError('digest input must be a BufferSource')); }
      try { var result = __chuzzDigest(String(name), bytes); return Promise.resolve(result.buffer); }
      catch (error) { return Promise.reject(error); }
    };
  }
  var subtleMethods = ['encrypt', 'decrypt', 'sign', 'verify', 'deriveKey', 'deriveBits',
    'importKey', 'exportKey', 'wrapKey', 'unwrapKey', 'generateKey'];
  if (typeof g.crypto.subtle !== 'undefined') {
    for (var i = 0; i < subtleMethods.length; i++) {
      if (typeof g.crypto.subtle[subtleMethods[i]] === 'undefined') {
        g.crypto.subtle[subtleMethods[i]] = function () {
          return Promise.reject(new DOMException('This SubtleCrypto method is unsupported', 'NotSupportedError'));
        };
      }
    }
  }
  if (typeof g.Storage === 'undefined') {
    g.Storage = function Storage() {
      throw new TypeError("Illegal constructor");
    };
  }
  if (typeof g.sessionStorage !== 'undefined' &&
      typeof g.sessionStorage.markSensitive === 'undefined' &&
      typeof __chuzzSessionMarkSensitive === 'function') {
    g.sessionStorage.markSensitive = function (key) {
      return __chuzzSessionMarkSensitive(String(key));
    };
  }
})(globalThis);"#;

fn cached_source(
    slot: &OnceLock<Arc<PageSource>>,
    url: &'static str,
    text: &'static str,
) -> Arc<PageSource> {
    Arc::clone(slot.get_or_init(|| {
        Arc::new(PageSource {
            text: Arc::from(text),
            url: Arc::from(url),
        })
    }))
}

/// Install browser compatibility APIs in the document's own JavaScript realm.
pub fn install(document: &mut EkojitDocument) -> Result<(), String> {
    static CRYPTO_SRC: OnceLock<Arc<PageSource>> = OnceLock::new();
    static COMPAT_SRC: OnceLock<Arc<PageSource>> = OnceLock::new();
    static SCHEDULING_SRC: OnceLock<Arc<PageSource>> = OnceLock::new();
    document
        .eval_source(cached_source(
            &CRYPTO_SRC,
            "chuzz:page-compat/crypto-session",
            CRYPTO,
        ))
        .map_err(|error| format!("could not install Ekojit crypto and session APIs: {error}"))?;
    document
        .eval_source(cached_source(
            &COMPAT_SRC,
            "chuzz:page-compat/browser",
            COMPAT,
        ))
        .map_err(|error| format!("could not install Ekojit browser compatibility APIs: {error}"))?;
    document
        .eval_source(cached_source(
            &SCHEDULING_SRC,
            "chuzz:page-compat/scheduling",
            SCHEDULING,
        ))
        .map_err(|error| format!("could not install Ekojit scheduling APIs: {error}"))?;
    Ok(())
}
