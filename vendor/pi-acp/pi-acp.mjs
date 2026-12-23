#!/usr/bin/env node
// @bun
var __create = Object.create;
var __getProtoOf = Object.getPrototypeOf;
var __defProp = Object.defineProperty;
var __getOwnPropNames = Object.getOwnPropertyNames;
var __hasOwnProp = Object.prototype.hasOwnProperty;
function __accessProp(key) {
  return this[key];
}
var __toESMCache_node;
var __toESMCache_esm;
var __toESM = (mod, isNodeMode, target) => {
  var canCache = mod != null && typeof mod === "object";
  if (canCache) {
    var cache = isNodeMode ? __toESMCache_node ??= new WeakMap : __toESMCache_esm ??= new WeakMap;
    var cached = cache.get(mod);
    if (cached)
      return cached;
  }
  target = mod != null ? __create(__getProtoOf(mod)) : {};
  const to = isNodeMode || !mod || !mod.__esModule || !__hasOwnProp.call(mod, "default") ? __defProp(target, "default", { value: mod, enumerable: true }) : target;
  if (mod && typeof mod === "object" || typeof mod === "function") {
    for (let key of __getOwnPropNames(mod))
      if (!__hasOwnProp.call(to, key))
        __defProp(to, key, {
          get: __accessProp.bind(mod, key),
          enumerable: true
        });
  }
  if (canCache)
    cache.set(mod, to);
  return to;
};
var __commonJS = (cb, mod) => () => (mod || cb((mod = { exports: {} }).exports, mod), mod.exports);
var __require = import.meta.require;

// node_modules/isexe/windows.js
var require_windows = __commonJS(function(exports, module) {
  module.exports = isexe;
  isexe.sync = sync;
  var fs = __require("fs");
  function checkPathExt(path, options) {
    var pathext = options.pathExt !== undefined ? options.pathExt : process.env.PATHEXT;
    if (!pathext) {
      return true;
    }
    pathext = pathext.split(";");
    if (pathext.indexOf("") !== -1) {
      return true;
    }
    for (var i = 0;i < pathext.length; i++) {
      var p = pathext[i].toLowerCase();
      if (p && path.substr(-p.length).toLowerCase() === p) {
        return true;
      }
    }
    return false;
  }
  function checkStat(stat, path, options) {
    if (!stat.isSymbolicLink() && !stat.isFile()) {
      return false;
    }
    return checkPathExt(path, options);
  }
  function isexe(path, options, cb) {
    fs.stat(path, function(er, stat) {
      cb(er, er ? false : checkStat(stat, path, options));
    });
  }
  function sync(path, options) {
    return checkStat(fs.statSync(path), path, options);
  }
});

// node_modules/isexe/mode.js
var require_mode = __commonJS(function(exports, module) {
  module.exports = isexe;
  isexe.sync = sync;
  var fs = __require("fs");
  function isexe(path, options, cb) {
    fs.stat(path, function(er, stat) {
      cb(er, er ? false : checkStat(stat, options));
    });
  }
  function sync(path, options) {
    return checkStat(fs.statSync(path), options);
  }
  function checkStat(stat, options) {
    return stat.isFile() && checkMode(stat, options);
  }
  function checkMode(stat, options) {
    var mod = stat.mode;
    var uid = stat.uid;
    var gid = stat.gid;
    var myUid = options.uid !== undefined ? options.uid : process.getuid && process.getuid();
    var myGid = options.gid !== undefined ? options.gid : process.getgid && process.getgid();
    var u = parseInt("100", 8);
    var g = parseInt("010", 8);
    var o = parseInt("001", 8);
    var ug = u | g;
    var ret = mod & o || mod & g && gid === myGid || mod & u && uid === myUid || mod & ug && myUid === 0;
    return ret;
  }
});

// node_modules/isexe/index.js
var require_isexe = __commonJS(function(exports, module) {
  var fs = __require("fs");
  var core;
  if (process.platform === "win32" || global.TESTING_WINDOWS) {
    core = require_windows();
  } else {
    core = require_mode();
  }
  module.exports = isexe;
  isexe.sync = sync;
  function isexe(path, options, cb) {
    if (typeof options === "function") {
      cb = options;
      options = {};
    }
    if (!cb) {
      if (typeof Promise !== "function") {
        throw new TypeError("callback not provided");
      }
      return new Promise(function(resolve, reject) {
        isexe(path, options || {}, function(er, is) {
          if (er) {
            reject(er);
          } else {
            resolve(is);
          }
        });
      });
    }
    core(path, options || {}, function(er, is) {
      if (er) {
        if (er.code === "EACCES" || options && options.ignoreErrors) {
          er = null;
          is = false;
        }
      }
      cb(er, is);
    });
  }
  function sync(path, options) {
    try {
      return core.sync(path, options || {});
    } catch (er) {
      if (options && options.ignoreErrors || er.code === "EACCES") {
        return false;
      } else {
        throw er;
      }
    }
  }
});

// node_modules/which/which.js
var require_which = __commonJS(function(exports, module) {
  var isWindows = process.platform === "win32" || process.env.OSTYPE === "cygwin" || process.env.OSTYPE === "msys";
  var path = __require("path");
  var COLON = isWindows ? ";" : ":";
  var isexe = require_isexe();
  var getNotFoundError = (cmd) => Object.assign(new Error(`not found: ${cmd}`), { code: "ENOENT" });
  var getPathInfo = (cmd, opt) => {
    const colon = opt.colon || COLON;
    const pathEnv = cmd.match(/\//) || isWindows && cmd.match(/\\/) ? [""] : [
      ...isWindows ? [process.cwd()] : [],
      ...(opt.path || process.env.PATH || "").split(colon)
    ];
    const pathExtExe = isWindows ? opt.pathExt || process.env.PATHEXT || ".EXE;.CMD;.BAT;.COM" : "";
    const pathExt = isWindows ? pathExtExe.split(colon) : [""];
    if (isWindows) {
      if (cmd.indexOf(".") !== -1 && pathExt[0] !== "")
        pathExt.unshift("");
    }
    return {
      pathEnv,
      pathExt,
      pathExtExe
    };
  };
  var which = (cmd, opt, cb) => {
    if (typeof opt === "function") {
      cb = opt;
      opt = {};
    }
    if (!opt)
      opt = {};
    const { pathEnv, pathExt, pathExtExe } = getPathInfo(cmd, opt);
    const found = [];
    const step = (i) => new Promise((resolve, reject) => {
      if (i === pathEnv.length)
        return opt.all && found.length ? resolve(found) : reject(getNotFoundError(cmd));
      const ppRaw = pathEnv[i];
      const pathPart = /^".*"$/.test(ppRaw) ? ppRaw.slice(1, -1) : ppRaw;
      const pCmd = path.join(pathPart, cmd);
      const p = !pathPart && /^\.[\\\/]/.test(cmd) ? cmd.slice(0, 2) + pCmd : pCmd;
      resolve(subStep(p, i, 0));
    });
    const subStep = (p, i, ii) => new Promise((resolve, reject) => {
      if (ii === pathExt.length)
        return resolve(step(i + 1));
      const ext = pathExt[ii];
      isexe(p + ext, { pathExt: pathExtExe }, (er, is) => {
        if (!er && is) {
          if (opt.all)
            found.push(p + ext);
          else
            return resolve(p + ext);
        }
        return resolve(subStep(p, i, ii + 1));
      });
    });
    return cb ? step(0).then((res) => cb(null, res), cb) : step(0);
  };
  var whichSync = (cmd, opt) => {
    opt = opt || {};
    const { pathEnv, pathExt, pathExtExe } = getPathInfo(cmd, opt);
    const found = [];
    for (let i = 0;i < pathEnv.length; i++) {
      const ppRaw = pathEnv[i];
      const pathPart = /^".*"$/.test(ppRaw) ? ppRaw.slice(1, -1) : ppRaw;
      const pCmd = path.join(pathPart, cmd);
      const p = !pathPart && /^\.[\\\/]/.test(cmd) ? cmd.slice(0, 2) + pCmd : pCmd;
      for (let j = 0;j < pathExt.length; j++) {
        const cur = p + pathExt[j];
        try {
          const is = isexe.sync(cur, { pathExt: pathExtExe });
          if (is) {
            if (opt.all)
              found.push(cur);
            else
              return cur;
          }
        } catch (ex) {}
      }
    }
    if (opt.all && found.length)
      return found;
    if (opt.nothrow)
      return null;
    throw getNotFoundError(cmd);
  };
  module.exports = which;
  which.sync = whichSync;
});

// node_modules/path-key/index.js
var require_path_key = __commonJS(function(exports, module) {
  var pathKey = (options = {}) => {
    const environment = options.env || process.env;
    const platform = options.platform || process.platform;
    if (platform !== "win32") {
      return "PATH";
    }
    return Object.keys(environment).reverse().find((key) => key.toUpperCase() === "PATH") || "Path";
  };
  module.exports = pathKey;
  module.exports.default = pathKey;
});

// node_modules/cross-spawn/lib/util/resolveCommand.js
var require_resolveCommand = __commonJS(function(exports, module) {
  var path = __require("path");
  var which = require_which();
  var getPathKey = require_path_key();
  function getPathExt(env) {
    const key = Object.keys(env).find((name) => name.toUpperCase() === "PATHEXT");
    return key ? env[key] : undefined;
  }
  function resolveCommandAttempt(parsed, withoutPathExt) {
    const env = parsed.options.env || process.env;
    const cwd = process.cwd();
    const hasCustomCwd = parsed.options.cwd != null;
    const shouldSwitchCwd = hasCustomCwd && process.chdir !== undefined && !process.chdir.disabled;
    if (shouldSwitchCwd) {
      try {
        process.chdir(parsed.options.cwd);
      } catch (err) {}
    }
    let resolved;
    try {
      resolved = which.sync(parsed.command, {
        path: env[getPathKey({ env })],
        pathExt: withoutPathExt ? path.delimiter : getPathExt(env)
      });
    } catch (e) {} finally {
      if (shouldSwitchCwd) {
        process.chdir(cwd);
      }
    }
    if (resolved) {
      resolved = path.resolve(hasCustomCwd ? parsed.options.cwd : "", resolved);
    }
    return resolved;
  }
  function resolveCommand(parsed) {
    return resolveCommandAttempt(parsed) || resolveCommandAttempt(parsed, true);
  }
  module.exports = resolveCommand;
});

// node_modules/cross-spawn/lib/util/escape.js
var require_escape = __commonJS(function(exports, module) {
  var metaCharsRegExp = /([()\][!^"`<>&|;, *?])/g;
  var lineBreakRegExp = /[\r\n]/;
  function assertNoLineBreaks(arg) {
    if (lineBreakRegExp.test(arg)) {
      throw new TypeError("The command and its arguments cannot contain line breaks when executed through cmd.exe");
    }
  }
  function escapePercent(arg) {
    return arg.replace(/%/g, "%%cd:~,%");
  }
  function quoteArgument(arg, escapedQuote) {
    let quoted = '"';
    let backslashes = 0;
    for (const char of arg) {
      if (char === "\\") {
        backslashes += 1;
        continue;
      }
      if (char === '"') {
        quoted += "\\".repeat(backslashes * 2) + escapedQuote;
      } else {
        quoted += "\\".repeat(backslashes) + char;
      }
      backslashes = 0;
    }
    return `${quoted}${"\\".repeat(backslashes * 2)}"`;
  }
  function escapeCommand(arg) {
    assertNoLineBreaks(arg);
    return `"${escapePercent(arg)}"`;
  }
  function escapeArgument(arg) {
    arg = `${arg}`;
    assertNoLineBreaks(arg);
    arg = quoteArgument(arg, "\\\"");
    arg = escapePercent(arg.replace(metaCharsRegExp, "^$1"));
    return arg;
  }
  function escapeBatchCommand(arg) {
    assertNoLineBreaks(arg);
    return `"${escapePercent(arg)}"`;
  }
  function escapeBatchArgument(arg) {
    arg = `${arg}`;
    assertNoLineBreaks(arg);
    return escapePercent(quoteArgument(arg, '""'));
  }
  exports.command = escapeCommand;
  exports.argument = escapeArgument;
  exports.batchCommand = escapeBatchCommand;
  exports.batchArgument = escapeBatchArgument;
});

// node_modules/shebang-regex/index.js
var require_shebang_regex = __commonJS(function(exports, module) {
  module.exports = /^#!(.*)/;
});

// node_modules/shebang-command/index.js
var require_shebang_command = __commonJS(function(exports, module) {
  var shebangRegex = require_shebang_regex();
  module.exports = (string = "") => {
    const match = string.match(shebangRegex);
    if (!match) {
      return null;
    }
    const [path, argument] = match[0].replace(/#! ?/, "").split(" ");
    const binary = path.split("/").pop();
    if (binary === "env") {
      return argument;
    }
    return argument ? `${binary} ${argument}` : binary;
  };
});

// node_modules/cross-spawn/lib/util/readShebang.js
var require_readShebang = __commonJS(function(exports, module) {
  var fs = __require("fs");
  var shebangCommand = require_shebang_command();
  function readShebang(command) {
    const size = 150;
    const buffer = Buffer.alloc(size);
    let fd;
    try {
      fd = fs.openSync(command, "r");
      fs.readSync(fd, buffer, 0, size, 0);
    } catch (e) {} finally {
      if (fd !== undefined) {
        try {
          fs.closeSync(fd);
        } catch (e) {}
      }
    }
    return shebangCommand(buffer.toString());
  }
  module.exports = readShebang;
});

// node_modules/cross-spawn/lib/parse.js
var require_parse = __commonJS(function(exports, module) {
  var path = __require("path");
  var resolveCommand = require_resolveCommand();
  var escape = require_escape();
  var readShebang = require_readShebang();
  var isWin = process.platform === "win32";
  var isExecutableRegExp = /\.(?:com|exe)$/i;
  var isBatchFileRegExp = /\.(?:bat|cmd)$/i;
  var trailingDotsAndSpacesRegExp = /[.\s]+$/;
  function detectShebang(parsed) {
    parsed.file = resolveCommand(parsed);
    const shebang = parsed.file && readShebang(parsed.file);
    if (shebang) {
      parsed.args.unshift(parsed.file);
      parsed.command = shebang;
      return resolveCommand(parsed);
    }
    return parsed.file;
  }
  function isBatchFile(parsed, commandFile) {
    if (commandFile) {
      return isBatchFileRegExp.test(commandFile.replace(trailingDotsAndSpacesRegExp, ""));
    }
    const command = parsed.command.replace(trailingDotsAndSpacesRegExp, "");
    const file = command !== parsed.command ? resolveCommand(Object.assign({}, parsed, { command })) : null;
    return isBatchFileRegExp.test(file || command);
  }
  function parseNonShell(parsed) {
    if (!isWin) {
      return parsed;
    }
    parsed.command = parsed.command.replace(/"/g, "");
    const commandFile = detectShebang(parsed);
    const needsShell = !isExecutableRegExp.test(commandFile);
    if (parsed.options.forceShell || needsShell) {
      parsed.command = path.normalize(parsed.command);
      if (isBatchFile(parsed, commandFile)) {
        parsed.command = escape.batchCommand(commandFile ? path.normalize(commandFile) : parsed.command);
        parsed.args = parsed.args.map((arg) => escape.batchArgument(arg));
      } else {
        parsed.command = escape.command(parsed.command);
        parsed.args = parsed.args.map((arg) => escape.argument(arg));
      }
      const shellCommand = [parsed.command].concat(parsed.args).join(" ");
      parsed.args = ["/d", "/e:on", "/v:off", "/s", "/c", `"${shellCommand}"`];
      parsed.command = process.env.comspec || "cmd.exe";
      parsed.options.windowsVerbatimArguments = true;
    }
    return parsed;
  }
  function parse(command, args, options) {
    if (args && !Array.isArray(args)) {
      options = args;
      args = null;
    }
    args = args ? args.slice(0) : [];
    options = Object.assign({}, options);
    const parsed = {
      command,
      args,
      options,
      file: undefined,
      original: {
        command,
        args
      }
    };
    return options.shell ? parsed : parseNonShell(parsed);
  }
  module.exports = parse;
});

// node_modules/cross-spawn/lib/enoent.js
var require_enoent = __commonJS(function(exports, module) {
  var isWin = process.platform === "win32";
  function notFoundError(original, syscall) {
    return Object.assign(new Error(`${syscall} ${original.command} ENOENT`), {
      code: "ENOENT",
      errno: "ENOENT",
      syscall: `${syscall} ${original.command}`,
      path: original.command,
      spawnargs: original.args
    });
  }
  function hookChildProcess(cp, parsed) {
    if (!isWin) {
      return;
    }
    const originalEmit = cp.emit;
    cp.emit = function(name, arg1) {
      if (name === "exit") {
        const err = verifyENOENT(arg1, parsed);
        if (err) {
          return originalEmit.call(cp, "error", err);
        }
      }
      return originalEmit.apply(cp, arguments);
    };
  }
  function verifyENOENT(status, parsed) {
    if (isWin && status === 1 && !parsed.file) {
      return notFoundError(parsed.original, "spawn");
    }
    return null;
  }
  function verifyENOENTSync(status, parsed) {
    if (isWin && status === 1 && !parsed.file) {
      return notFoundError(parsed.original, "spawnSync");
    }
    return null;
  }
  module.exports = {
    hookChildProcess,
    verifyENOENT,
    verifyENOENTSync,
    notFoundError
  };
});

// node_modules/cross-spawn/index.js
var require_cross_spawn = __commonJS(function(exports, module) {
  var cp = __require("child_process");
  var parse = require_parse();
  var enoent = require_enoent();
  function spawn(command, args, options) {
    const parsed = parse(command, args, options);
    const spawned = cp.spawn(parsed.command, parsed.args, parsed.options);
    enoent.hookChildProcess(spawned, parsed);
    return spawned;
  }
  function spawnSync(command, args, options) {
    const parsed = parse(command, args, options);
    const result = cp.spawnSync(parsed.command, parsed.args, parsed.options);
    result.error = result.error || enoent.verifyENOENTSync(result.status, parsed);
    return result;
  }
  module.exports = spawn;
  module.exports.spawn = spawn;
  module.exports.sync = spawnSync;
  module.exports._parse = parse;
  module.exports._enoent = enoent;
});

// node_modules/zod/v4/core/core.js
var NEVER = Object.freeze({
  status: "aborted"
});
function $constructor(name, initializer, params) {
  function init(inst, def) {
    var _a;
    Object.defineProperty(inst, "_zod", {
      value: inst._zod ?? {},
      enumerable: false
    });
    (_a = inst._zod).traits ?? (_a.traits = new Set);
    inst._zod.traits.add(name);
    initializer(inst, def);
    for (const k in _.prototype) {
      if (!(k in inst))
        Object.defineProperty(inst, k, { value: _.prototype[k].bind(inst) });
    }
    inst._zod.constr = _;
    inst._zod.def = def;
  }
  const Parent = params?.Parent ?? Object;

  class Definition extends Parent {
  }
  Object.defineProperty(Definition, "name", { value: name });
  function _(def) {
    var _a;
    const inst = params?.Parent ? new Definition : this;
    init(inst, def);
    (_a = inst._zod).deferred ?? (_a.deferred = []);
    for (const fn of inst._zod.deferred) {
      fn();
    }
    return inst;
  }
  Object.defineProperty(_, "init", { value: init });
  Object.defineProperty(_, Symbol.hasInstance, {
    value: (inst) => {
      if (params?.Parent && inst instanceof params.Parent)
        return true;
      return inst?._zod?.traits?.has(name);
    }
  });
  Object.defineProperty(_, "name", { value: name });
  return _;
}
var $brand = Symbol("zod_brand");

class $ZodAsyncError extends Error {
  constructor() {
    super(`Encountered Promise during synchronous parse. Use .parseAsync() instead.`);
  }
}
var globalConfig = {};
function config(newConfig) {
  if (newConfig)
    Object.assign(globalConfig, newConfig);
  return globalConfig;
}
// node_modules/zod/v4/core/util.js
function getEnumValues(entries) {
  const numericValues = Object.values(entries).filter((v) => typeof v === "number");
  const values = Object.entries(entries).filter(([k, _]) => numericValues.indexOf(+k) === -1).map(([_, v]) => v);
  return values;
}
function joinValues(array, separator = "|") {
  return array.map((val) => stringifyPrimitive(val)).join(separator);
}
function jsonStringifyReplacer(_, value) {
  if (typeof value === "bigint")
    return value.toString();
  return value;
}
function cached(getter) {
  const set = false;
  return {
    get value() {
      if (!set) {
        const value = getter();
        Object.defineProperty(this, "value", { value });
        return value;
      }
      throw new Error("cached value already set");
    }
  };
}
function nullish(input) {
  return input === null || input === undefined;
}
function cleanRegex(source) {
  const start = source.startsWith("^") ? 1 : 0;
  const end = source.endsWith("$") ? source.length - 1 : source.length;
  return source.slice(start, end);
}
function floatSafeRemainder(val, step) {
  const valDecCount = (val.toString().split(".")[1] || "").length;
  const stepDecCount = (step.toString().split(".")[1] || "").length;
  const decCount = valDecCount > stepDecCount ? valDecCount : stepDecCount;
  const valInt = Number.parseInt(val.toFixed(decCount).replace(".", ""));
  const stepInt = Number.parseInt(step.toFixed(decCount).replace(".", ""));
  return valInt % stepInt / 10 ** decCount;
}
function defineLazy(object, key, getter) {
  const set = false;
  Object.defineProperty(object, key, {
    get() {
      if (!set) {
        const value = getter();
        object[key] = value;
        return value;
      }
      throw new Error("cached value already set");
    },
    set(v) {
      Object.defineProperty(object, key, {
        value: v
      });
    },
    configurable: true
  });
}
function assignProp(target, prop, value) {
  Object.defineProperty(target, prop, {
    value,
    writable: true,
    enumerable: true,
    configurable: true
  });
}
function esc(str) {
  return JSON.stringify(str);
}
var captureStackTrace = Error.captureStackTrace ? Error.captureStackTrace : (..._args) => {};
function isObject(data) {
  return typeof data === "object" && data !== null && !Array.isArray(data);
}
var allowsEval = cached(() => {
  if (typeof navigator !== "undefined" && navigator?.userAgent?.includes("Cloudflare")) {
    return false;
  }
  try {
    const F = Function;
    new F("");
    return true;
  } catch (_) {
    return false;
  }
});
function isPlainObject(o) {
  if (isObject(o) === false)
    return false;
  const ctor = o.constructor;
  if (ctor === undefined)
    return true;
  const prot = ctor.prototype;
  if (isObject(prot) === false)
    return false;
  if (Object.prototype.hasOwnProperty.call(prot, "isPrototypeOf") === false) {
    return false;
  }
  return true;
}
var propertyKeyTypes = new Set(["string", "number", "symbol"]);
var primitiveTypes = new Set(["string", "number", "bigint", "boolean", "symbol", "undefined"]);
function escapeRegex(str) {
  return str.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
function clone(inst, def, params) {
  const cl = new inst._zod.constr(def ?? inst._zod.def);
  if (!def || params?.parent)
    cl._zod.parent = inst;
  return cl;
}
function normalizeParams(_params) {
  const params = _params;
  if (!params)
    return {};
  if (typeof params === "string")
    return { error: () => params };
  if (params?.message !== undefined) {
    if (params?.error !== undefined)
      throw new Error("Cannot specify both `message` and `error` params");
    params.error = params.message;
  }
  delete params.message;
  if (typeof params.error === "string")
    return { ...params, error: () => params.error };
  return params;
}
function stringifyPrimitive(value) {
  if (typeof value === "bigint")
    return value.toString() + "n";
  if (typeof value === "string")
    return `"${value}"`;
  return `${value}`;
}
function optionalKeys(shape) {
  return Object.keys(shape).filter((k) => {
    return shape[k]._zod.optin === "optional" && shape[k]._zod.optout === "optional";
  });
}
var NUMBER_FORMAT_RANGES = {
  safeint: [Number.MIN_SAFE_INTEGER, Number.MAX_SAFE_INTEGER],
  int32: [-2147483648, 2147483647],
  uint32: [0, 4294967295],
  float32: [-340282346638528860000000000000000000000, 340282346638528860000000000000000000000],
  float64: [-Number.MAX_VALUE, Number.MAX_VALUE]
};
function pick(schema, mask) {
  const newShape = {};
  const currDef = schema._zod.def;
  for (const key in mask) {
    if (!(key in currDef.shape)) {
      throw new Error(`Unrecognized key: "${key}"`);
    }
    if (!mask[key])
      continue;
    newShape[key] = currDef.shape[key];
  }
  return clone(schema, {
    ...schema._zod.def,
    shape: newShape,
    checks: []
  });
}
function omit(schema, mask) {
  const newShape = { ...schema._zod.def.shape };
  const currDef = schema._zod.def;
  for (const key in mask) {
    if (!(key in currDef.shape)) {
      throw new Error(`Unrecognized key: "${key}"`);
    }
    if (!mask[key])
      continue;
    delete newShape[key];
  }
  return clone(schema, {
    ...schema._zod.def,
    shape: newShape,
    checks: []
  });
}
function extend(schema, shape) {
  if (!isPlainObject(shape)) {
    throw new Error("Invalid input to extend: expected a plain object");
  }
  const def = {
    ...schema._zod.def,
    get shape() {
      const _shape = { ...schema._zod.def.shape, ...shape };
      assignProp(this, "shape", _shape);
      return _shape;
    },
    checks: []
  };
  return clone(schema, def);
}
function merge(a, b) {
  return clone(a, {
    ...a._zod.def,
    get shape() {
      const _shape = { ...a._zod.def.shape, ...b._zod.def.shape };
      assignProp(this, "shape", _shape);
      return _shape;
    },
    catchall: b._zod.def.catchall,
    checks: []
  });
}
function partial(Class, schema, mask) {
  const oldShape = schema._zod.def.shape;
  const shape = { ...oldShape };
  if (mask) {
    for (const key in mask) {
      if (!(key in oldShape)) {
        throw new Error(`Unrecognized key: "${key}"`);
      }
      if (!mask[key])
        continue;
      shape[key] = Class ? new Class({
        type: "optional",
        innerType: oldShape[key]
      }) : oldShape[key];
    }
  } else {
    for (const key in oldShape) {
      shape[key] = Class ? new Class({
        type: "optional",
        innerType: oldShape[key]
      }) : oldShape[key];
    }
  }
  return clone(schema, {
    ...schema._zod.def,
    shape,
    checks: []
  });
}
function required(Class, schema, mask) {
  const oldShape = schema._zod.def.shape;
  const shape = { ...oldShape };
  if (mask) {
    for (const key in mask) {
      if (!(key in shape)) {
        throw new Error(`Unrecognized key: "${key}"`);
      }
      if (!mask[key])
        continue;
      shape[key] = new Class({
        type: "nonoptional",
        innerType: oldShape[key]
      });
    }
  } else {
    for (const key in oldShape) {
      shape[key] = new Class({
        type: "nonoptional",
        innerType: oldShape[key]
      });
    }
  }
  return clone(schema, {
    ...schema._zod.def,
    shape,
    checks: []
  });
}
function aborted(x, startIndex = 0) {
  for (let i = startIndex;i < x.issues.length; i++) {
    if (x.issues[i]?.continue !== true)
      return true;
  }
  return false;
}
function prefixIssues(path, issues) {
  return issues.map((iss) => {
    var _a;
    (_a = iss).path ?? (_a.path = []);
    iss.path.unshift(path);
    return iss;
  });
}
function unwrapMessage(message) {
  return typeof message === "string" ? message : message?.message;
}
function finalizeIssue(iss, ctx, config) {
  const full = { ...iss, path: iss.path ?? [] };
  if (!iss.message) {
    const message = unwrapMessage(iss.inst?._zod.def?.error?.(iss)) ?? unwrapMessage(ctx?.error?.(iss)) ?? unwrapMessage(config.customError?.(iss)) ?? unwrapMessage(config.localeError?.(iss)) ?? "Invalid input";
    full.message = message;
  }
  delete full.inst;
  delete full.continue;
  if (!ctx?.reportInput) {
    delete full.input;
  }
  return full;
}
function getLengthableOrigin(input) {
  if (Array.isArray(input))
    return "array";
  if (typeof input === "string")
    return "string";
  return "unknown";
}
function issue(...args) {
  const [iss, input, inst] = args;
  if (typeof iss === "string") {
    return {
      message: iss,
      code: "custom",
      input,
      inst
    };
  }
  return { ...iss };
}

// node_modules/zod/v4/core/errors.js
var initializer = (inst, def) => {
  inst.name = "$ZodError";
  Object.defineProperty(inst, "_zod", {
    value: inst._zod,
    enumerable: false
  });
  Object.defineProperty(inst, "issues", {
    value: def,
    enumerable: false
  });
  Object.defineProperty(inst, "message", {
    get() {
      return JSON.stringify(def, jsonStringifyReplacer, 2);
    },
    enumerable: true
  });
  Object.defineProperty(inst, "toString", {
    value: () => inst.message,
    enumerable: false
  });
};
var $ZodError = $constructor("$ZodError", initializer);
var $ZodRealError = $constructor("$ZodError", initializer, { Parent: Error });
function flattenError(error, mapper = (issue) => issue.message) {
  const fieldErrors = {};
  const formErrors = [];
  for (const sub of error.issues) {
    if (sub.path.length > 0) {
      fieldErrors[sub.path[0]] = fieldErrors[sub.path[0]] || [];
      fieldErrors[sub.path[0]].push(mapper(sub));
    } else {
      formErrors.push(mapper(sub));
    }
  }
  return { formErrors, fieldErrors };
}
function formatError(error, _mapper) {
  const mapper = _mapper || function(issue) {
    return issue.message;
  };
  const fieldErrors = { _errors: [] };
  const processError = (error) => {
    for (const issue of error.issues) {
      if (issue.code === "invalid_union" && issue.errors.length) {
        issue.errors.map((issues) => processError({ issues }));
      } else if (issue.code === "invalid_key") {
        processError({ issues: issue.issues });
      } else if (issue.code === "invalid_element") {
        processError({ issues: issue.issues });
      } else if (issue.path.length === 0) {
        fieldErrors._errors.push(mapper(issue));
      } else {
        let curr = fieldErrors;
        let i = 0;
        while (i < issue.path.length) {
          const el = issue.path[i];
          const terminal = i === issue.path.length - 1;
          if (!terminal) {
            curr[el] = curr[el] || { _errors: [] };
          } else {
            curr[el] = curr[el] || { _errors: [] };
            curr[el]._errors.push(mapper(issue));
          }
          curr = curr[el];
          i++;
        }
      }
    }
  };
  processError(error);
  return fieldErrors;
}

// node_modules/zod/v4/core/parse.js
var _parse = (_Err) => (schema, value, _ctx, _params) => {
  const ctx = _ctx ? Object.assign(_ctx, { async: false }) : { async: false };
  const result = schema._zod.run({ value, issues: [] }, ctx);
  if (result instanceof Promise) {
    throw new $ZodAsyncError;
  }
  if (result.issues.length) {
    const e = new (_params?.Err ?? _Err)(result.issues.map((iss) => finalizeIssue(iss, ctx, config())));
    captureStackTrace(e, _params?.callee);
    throw e;
  }
  return result.value;
};
var _parseAsync = (_Err) => async (schema, value, _ctx, params) => {
  const ctx = _ctx ? Object.assign(_ctx, { async: true }) : { async: true };
  let result = schema._zod.run({ value, issues: [] }, ctx);
  if (result instanceof Promise)
    result = await result;
  if (result.issues.length) {
    const e = new (params?.Err ?? _Err)(result.issues.map((iss) => finalizeIssue(iss, ctx, config())));
    captureStackTrace(e, params?.callee);
    throw e;
  }
  return result.value;
};
var _safeParse = (_Err) => (schema, value, _ctx) => {
  const ctx = _ctx ? { ..._ctx, async: false } : { async: false };
  const result = schema._zod.run({ value, issues: [] }, ctx);
  if (result instanceof Promise) {
    throw new $ZodAsyncError;
  }
  return result.issues.length ? {
    success: false,
    error: new (_Err ?? $ZodError)(result.issues.map((iss) => finalizeIssue(iss, ctx, config())))
  } : { success: true, data: result.value };
};
var safeParse = /* @__PURE__ */ _safeParse($ZodRealError);
var _safeParseAsync = (_Err) => async (schema, value, _ctx) => {
  const ctx = _ctx ? Object.assign(_ctx, { async: true }) : { async: true };
  let result = schema._zod.run({ value, issues: [] }, ctx);
  if (result instanceof Promise)
    result = await result;
  return result.issues.length ? {
    success: false,
    error: new _Err(result.issues.map((iss) => finalizeIssue(iss, ctx, config())))
  } : { success: true, data: result.value };
};
var safeParseAsync = /* @__PURE__ */ _safeParseAsync($ZodRealError);
// node_modules/zod/v4/core/regexes.js
var cuid = /^[cC][^\s-]{8,}$/;
var cuid2 = /^[0-9a-z]+$/;
var ulid = /^[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{26}$/;
var xid = /^[0-9a-vA-V]{20}$/;
var ksuid = /^[A-Za-z0-9]{27}$/;
var nanoid = /^[a-zA-Z0-9_-]{21}$/;
var duration = /^P(?:(\d+W)|(?!.*W)(?=\d|T\d)(\d+Y)?(\d+M)?(\d+D)?(T(?=\d)(\d+H)?(\d+M)?(\d+([.,]\d+)?S)?)?)$/;
var guid = /^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})$/;
var uuid = (version) => {
  if (!version)
    return /^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000)$/;
  return new RegExp(`^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-${version}[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12})$`);
};
var email = /^(?!\.)(?!.*\.\.)([A-Za-z0-9_'+\-\.]*)[A-Za-z0-9_+-]@([A-Za-z0-9][A-Za-z0-9\-]*\.)+[A-Za-z]{2,}$/;
var _emoji = `^(\\p{Extended_Pictographic}|\\p{Emoji_Component})+$`;
function emoji() {
  return new RegExp(_emoji, "u");
}
var ipv4 = /^(?:(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])$/;
var ipv6 = /^(([0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|::|([0-9a-fA-F]{1,4})?::([0-9a-fA-F]{1,4}:?){0,6})$/;
var cidrv4 = /^((25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])\.){3}(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])\/([0-9]|[1-2][0-9]|3[0-2])$/;
var cidrv6 = /^(([0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|::|([0-9a-fA-F]{1,4})?::([0-9a-fA-F]{1,4}:?){0,6})\/(12[0-8]|1[01][0-9]|[1-9]?[0-9])$/;
var base64 = /^$|^(?:[0-9a-zA-Z+/]{4})*(?:(?:[0-9a-zA-Z+/]{2}==)|(?:[0-9a-zA-Z+/]{3}=))?$/;
var base64url = /^[A-Za-z0-9_-]*$/;
var hostname = /^([a-zA-Z0-9-]+\.)*[a-zA-Z0-9-]+$/;
var e164 = /^\+(?:[0-9]){6,14}[0-9]$/;
var dateSource = `(?:(?:\\d\\d[2468][048]|\\d\\d[13579][26]|\\d\\d0[48]|[02468][048]00|[13579][26]00)-02-29|\\d{4}-(?:(?:0[13578]|1[02])-(?:0[1-9]|[12]\\d|3[01])|(?:0[469]|11)-(?:0[1-9]|[12]\\d|30)|(?:02)-(?:0[1-9]|1\\d|2[0-8])))`;
var date = /* @__PURE__ */ new RegExp(`^${dateSource}$`);
function timeSource(args) {
  const hhmm = `(?:[01]\\d|2[0-3]):[0-5]\\d`;
  const regex = typeof args.precision === "number" ? args.precision === -1 ? `${hhmm}` : args.precision === 0 ? `${hhmm}:[0-5]\\d` : `${hhmm}:[0-5]\\d\\.\\d{${args.precision}}` : `${hhmm}(?::[0-5]\\d(?:\\.\\d+)?)?`;
  return regex;
}
function time(args) {
  return new RegExp(`^${timeSource(args)}$`);
}
function datetime(args) {
  const time = timeSource({ precision: args.precision });
  const opts = ["Z"];
  if (args.local)
    opts.push("");
  if (args.offset)
    opts.push(`([+-]\\d{2}:\\d{2})`);
  const timeRegex = `${time}(?:${opts.join("|")})`;
  return new RegExp(`^${dateSource}T(?:${timeRegex})$`);
}
var string = (params) => {
  const regex = params ? `[\\s\\S]{${params?.minimum ?? 0},${params?.maximum ?? ""}}` : `[\\s\\S]*`;
  return new RegExp(`^${regex}$`);
};
var integer = /^\d+$/;
var number = /^-?\d+(?:\.\d+)?/i;
var boolean = /true|false/i;
var lowercase = /^[^A-Z]*$/;
var uppercase = /^[^a-z]*$/;

// node_modules/zod/v4/core/checks.js
var $ZodCheck = /* @__PURE__ */ $constructor("$ZodCheck", (inst, def) => {
  var _a;
  inst._zod ?? (inst._zod = {});
  inst._zod.def = def;
  (_a = inst._zod).onattach ?? (_a.onattach = []);
});
var numericOriginMap = {
  number: "number",
  bigint: "bigint",
  object: "date"
};
var $ZodCheckLessThan = /* @__PURE__ */ $constructor("$ZodCheckLessThan", (inst, def) => {
  $ZodCheck.init(inst, def);
  const origin = numericOriginMap[typeof def.value];
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    const curr = (def.inclusive ? bag.maximum : bag.exclusiveMaximum) ?? Number.POSITIVE_INFINITY;
    if (def.value < curr) {
      if (def.inclusive)
        bag.maximum = def.value;
      else
        bag.exclusiveMaximum = def.value;
    }
  });
  inst._zod.check = (payload) => {
    if (def.inclusive ? payload.value <= def.value : payload.value < def.value) {
      return;
    }
    payload.issues.push({
      origin,
      code: "too_big",
      maximum: def.value,
      input: payload.value,
      inclusive: def.inclusive,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckGreaterThan = /* @__PURE__ */ $constructor("$ZodCheckGreaterThan", (inst, def) => {
  $ZodCheck.init(inst, def);
  const origin = numericOriginMap[typeof def.value];
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    const curr = (def.inclusive ? bag.minimum : bag.exclusiveMinimum) ?? Number.NEGATIVE_INFINITY;
    if (def.value > curr) {
      if (def.inclusive)
        bag.minimum = def.value;
      else
        bag.exclusiveMinimum = def.value;
    }
  });
  inst._zod.check = (payload) => {
    if (def.inclusive ? payload.value >= def.value : payload.value > def.value) {
      return;
    }
    payload.issues.push({
      origin,
      code: "too_small",
      minimum: def.value,
      input: payload.value,
      inclusive: def.inclusive,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckMultipleOf = /* @__PURE__ */ $constructor("$ZodCheckMultipleOf", (inst, def) => {
  $ZodCheck.init(inst, def);
  inst._zod.onattach.push((inst) => {
    var _a;
    (_a = inst._zod.bag).multipleOf ?? (_a.multipleOf = def.value);
  });
  inst._zod.check = (payload) => {
    if (typeof payload.value !== typeof def.value)
      throw new Error("Cannot mix number and bigint in multiple_of check.");
    const isMultiple = typeof payload.value === "bigint" ? payload.value % def.value === BigInt(0) : floatSafeRemainder(payload.value, def.value) === 0;
    if (isMultiple)
      return;
    payload.issues.push({
      origin: typeof payload.value,
      code: "not_multiple_of",
      divisor: def.value,
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckNumberFormat = /* @__PURE__ */ $constructor("$ZodCheckNumberFormat", (inst, def) => {
  $ZodCheck.init(inst, def);
  def.format = def.format || "float64";
  const isInt = def.format?.includes("int");
  const origin = isInt ? "int" : "number";
  const [minimum, maximum] = NUMBER_FORMAT_RANGES[def.format];
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.format = def.format;
    bag.minimum = minimum;
    bag.maximum = maximum;
    if (isInt)
      bag.pattern = integer;
  });
  inst._zod.check = (payload) => {
    const input = payload.value;
    if (isInt) {
      if (!Number.isInteger(input)) {
        payload.issues.push({
          expected: origin,
          format: def.format,
          code: "invalid_type",
          input,
          inst
        });
        return;
      }
      if (!Number.isSafeInteger(input)) {
        if (input > 0) {
          payload.issues.push({
            input,
            code: "too_big",
            maximum: Number.MAX_SAFE_INTEGER,
            note: "Integers must be within the safe integer range.",
            inst,
            origin,
            continue: !def.abort
          });
        } else {
          payload.issues.push({
            input,
            code: "too_small",
            minimum: Number.MIN_SAFE_INTEGER,
            note: "Integers must be within the safe integer range.",
            inst,
            origin,
            continue: !def.abort
          });
        }
        return;
      }
    }
    if (input < minimum) {
      payload.issues.push({
        origin: "number",
        input,
        code: "too_small",
        minimum,
        inclusive: true,
        inst,
        continue: !def.abort
      });
    }
    if (input > maximum) {
      payload.issues.push({
        origin: "number",
        input,
        code: "too_big",
        maximum,
        inst
      });
    }
  };
});
var $ZodCheckMaxLength = /* @__PURE__ */ $constructor("$ZodCheckMaxLength", (inst, def) => {
  var _a;
  $ZodCheck.init(inst, def);
  (_a = inst._zod.def).when ?? (_a.when = (payload) => {
    const val = payload.value;
    return !nullish(val) && val.length !== undefined;
  });
  inst._zod.onattach.push((inst) => {
    const curr = inst._zod.bag.maximum ?? Number.POSITIVE_INFINITY;
    if (def.maximum < curr)
      inst._zod.bag.maximum = def.maximum;
  });
  inst._zod.check = (payload) => {
    const input = payload.value;
    const length = input.length;
    if (length <= def.maximum)
      return;
    const origin = getLengthableOrigin(input);
    payload.issues.push({
      origin,
      code: "too_big",
      maximum: def.maximum,
      inclusive: true,
      input,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckMinLength = /* @__PURE__ */ $constructor("$ZodCheckMinLength", (inst, def) => {
  var _a;
  $ZodCheck.init(inst, def);
  (_a = inst._zod.def).when ?? (_a.when = (payload) => {
    const val = payload.value;
    return !nullish(val) && val.length !== undefined;
  });
  inst._zod.onattach.push((inst) => {
    const curr = inst._zod.bag.minimum ?? Number.NEGATIVE_INFINITY;
    if (def.minimum > curr)
      inst._zod.bag.minimum = def.minimum;
  });
  inst._zod.check = (payload) => {
    const input = payload.value;
    const length = input.length;
    if (length >= def.minimum)
      return;
    const origin = getLengthableOrigin(input);
    payload.issues.push({
      origin,
      code: "too_small",
      minimum: def.minimum,
      inclusive: true,
      input,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckLengthEquals = /* @__PURE__ */ $constructor("$ZodCheckLengthEquals", (inst, def) => {
  var _a;
  $ZodCheck.init(inst, def);
  (_a = inst._zod.def).when ?? (_a.when = (payload) => {
    const val = payload.value;
    return !nullish(val) && val.length !== undefined;
  });
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.minimum = def.length;
    bag.maximum = def.length;
    bag.length = def.length;
  });
  inst._zod.check = (payload) => {
    const input = payload.value;
    const length = input.length;
    if (length === def.length)
      return;
    const origin = getLengthableOrigin(input);
    const tooBig = length > def.length;
    payload.issues.push({
      origin,
      ...tooBig ? { code: "too_big", maximum: def.length } : { code: "too_small", minimum: def.length },
      inclusive: true,
      exact: true,
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckStringFormat = /* @__PURE__ */ $constructor("$ZodCheckStringFormat", (inst, def) => {
  var _a, _b;
  $ZodCheck.init(inst, def);
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.format = def.format;
    if (def.pattern) {
      bag.patterns ?? (bag.patterns = new Set);
      bag.patterns.add(def.pattern);
    }
  });
  if (def.pattern)
    (_a = inst._zod).check ?? (_a.check = (payload) => {
      def.pattern.lastIndex = 0;
      if (def.pattern.test(payload.value))
        return;
      payload.issues.push({
        origin: "string",
        code: "invalid_format",
        format: def.format,
        input: payload.value,
        ...def.pattern ? { pattern: def.pattern.toString() } : {},
        inst,
        continue: !def.abort
      });
    });
  else
    (_b = inst._zod).check ?? (_b.check = () => {});
});
var $ZodCheckRegex = /* @__PURE__ */ $constructor("$ZodCheckRegex", (inst, def) => {
  $ZodCheckStringFormat.init(inst, def);
  inst._zod.check = (payload) => {
    def.pattern.lastIndex = 0;
    if (def.pattern.test(payload.value))
      return;
    payload.issues.push({
      origin: "string",
      code: "invalid_format",
      format: "regex",
      input: payload.value,
      pattern: def.pattern.toString(),
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckLowerCase = /* @__PURE__ */ $constructor("$ZodCheckLowerCase", (inst, def) => {
  def.pattern ?? (def.pattern = lowercase);
  $ZodCheckStringFormat.init(inst, def);
});
var $ZodCheckUpperCase = /* @__PURE__ */ $constructor("$ZodCheckUpperCase", (inst, def) => {
  def.pattern ?? (def.pattern = uppercase);
  $ZodCheckStringFormat.init(inst, def);
});
var $ZodCheckIncludes = /* @__PURE__ */ $constructor("$ZodCheckIncludes", (inst, def) => {
  $ZodCheck.init(inst, def);
  const escapedRegex = escapeRegex(def.includes);
  const pattern = new RegExp(typeof def.position === "number" ? `^.{${def.position}}${escapedRegex}` : escapedRegex);
  def.pattern = pattern;
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.patterns ?? (bag.patterns = new Set);
    bag.patterns.add(pattern);
  });
  inst._zod.check = (payload) => {
    if (payload.value.includes(def.includes, def.position))
      return;
    payload.issues.push({
      origin: "string",
      code: "invalid_format",
      format: "includes",
      includes: def.includes,
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckStartsWith = /* @__PURE__ */ $constructor("$ZodCheckStartsWith", (inst, def) => {
  $ZodCheck.init(inst, def);
  const pattern = new RegExp(`^${escapeRegex(def.prefix)}.*`);
  def.pattern ?? (def.pattern = pattern);
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.patterns ?? (bag.patterns = new Set);
    bag.patterns.add(pattern);
  });
  inst._zod.check = (payload) => {
    if (payload.value.startsWith(def.prefix))
      return;
    payload.issues.push({
      origin: "string",
      code: "invalid_format",
      format: "starts_with",
      prefix: def.prefix,
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckEndsWith = /* @__PURE__ */ $constructor("$ZodCheckEndsWith", (inst, def) => {
  $ZodCheck.init(inst, def);
  const pattern = new RegExp(`.*${escapeRegex(def.suffix)}$`);
  def.pattern ?? (def.pattern = pattern);
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.patterns ?? (bag.patterns = new Set);
    bag.patterns.add(pattern);
  });
  inst._zod.check = (payload) => {
    if (payload.value.endsWith(def.suffix))
      return;
    payload.issues.push({
      origin: "string",
      code: "invalid_format",
      format: "ends_with",
      suffix: def.suffix,
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodCheckOverwrite = /* @__PURE__ */ $constructor("$ZodCheckOverwrite", (inst, def) => {
  $ZodCheck.init(inst, def);
  inst._zod.check = (payload) => {
    payload.value = def.tx(payload.value);
  };
});

// node_modules/zod/v4/core/doc.js
class Doc {
  constructor(args = []) {
    this.content = [];
    this.indent = 0;
    if (this)
      this.args = args;
  }
  indented(fn) {
    this.indent += 1;
    fn(this);
    this.indent -= 1;
  }
  write(arg) {
    if (typeof arg === "function") {
      arg(this, { execution: "sync" });
      arg(this, { execution: "async" });
      return;
    }
    const content = arg;
    const lines = content.split(`
`).filter((x) => x);
    const minIndent = Math.min(...lines.map((x) => x.length - x.trimStart().length));
    const dedented = lines.map((x) => x.slice(minIndent)).map((x) => " ".repeat(this.indent * 2) + x);
    for (const line of dedented) {
      this.content.push(line);
    }
  }
  compile() {
    const F = Function;
    const args = this?.args;
    const content = this?.content ?? [``];
    const lines = [...content.map((x) => `  ${x}`)];
    return new F(...args, lines.join(`
`));
  }
}

// node_modules/zod/v4/core/versions.js
var version = {
  major: 4,
  minor: 0,
  patch: 0
};

// node_modules/zod/v4/core/schemas.js
var $ZodType = /* @__PURE__ */ $constructor("$ZodType", (inst, def) => {
  var _a;
  inst ?? (inst = {});
  inst._zod.def = def;
  inst._zod.bag = inst._zod.bag || {};
  inst._zod.version = version;
  const checks = [...inst._zod.def.checks ?? []];
  if (inst._zod.traits.has("$ZodCheck")) {
    checks.unshift(inst);
  }
  for (const ch of checks) {
    for (const fn of ch._zod.onattach) {
      fn(inst);
    }
  }
  if (checks.length === 0) {
    (_a = inst._zod).deferred ?? (_a.deferred = []);
    inst._zod.deferred?.push(() => {
      inst._zod.run = inst._zod.parse;
    });
  } else {
    const runChecks = (payload, checks, ctx) => {
      let isAborted = aborted(payload);
      let asyncResult;
      for (const ch of checks) {
        if (ch._zod.def.when) {
          const shouldRun = ch._zod.def.when(payload);
          if (!shouldRun)
            continue;
        } else if (isAborted) {
          continue;
        }
        const currLen = payload.issues.length;
        const _ = ch._zod.check(payload);
        if (_ instanceof Promise && ctx?.async === false) {
          throw new $ZodAsyncError;
        }
        if (asyncResult || _ instanceof Promise) {
          asyncResult = (asyncResult ?? Promise.resolve()).then(async () => {
            await _;
            const nextLen = payload.issues.length;
            if (nextLen === currLen)
              return;
            if (!isAborted)
              isAborted = aborted(payload, currLen);
          });
        } else {
          const nextLen = payload.issues.length;
          if (nextLen === currLen)
            continue;
          if (!isAborted)
            isAborted = aborted(payload, currLen);
        }
      }
      if (asyncResult) {
        return asyncResult.then(() => {
          return payload;
        });
      }
      return payload;
    };
    inst._zod.run = (payload, ctx) => {
      const result = inst._zod.parse(payload, ctx);
      if (result instanceof Promise) {
        if (ctx.async === false)
          throw new $ZodAsyncError;
        return result.then((result) => runChecks(result, checks, ctx));
      }
      return runChecks(result, checks, ctx);
    };
  }
  inst["~standard"] = {
    validate: (value) => {
      try {
        const r = safeParse(inst, value);
        return r.success ? { value: r.data } : { issues: r.error?.issues };
      } catch (_) {
        return safeParseAsync(inst, value).then((r) => r.success ? { value: r.data } : { issues: r.error?.issues });
      }
    },
    vendor: "zod",
    version: 1
  };
});
var $ZodString = /* @__PURE__ */ $constructor("$ZodString", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.pattern = [...inst?._zod.bag?.patterns ?? []].pop() ?? string(inst._zod.bag);
  inst._zod.parse = (payload, _) => {
    if (def.coerce)
      try {
        payload.value = String(payload.value);
      } catch (_) {}
    if (typeof payload.value === "string")
      return payload;
    payload.issues.push({
      expected: "string",
      code: "invalid_type",
      input: payload.value,
      inst
    });
    return payload;
  };
});
var $ZodStringFormat = /* @__PURE__ */ $constructor("$ZodStringFormat", (inst, def) => {
  $ZodCheckStringFormat.init(inst, def);
  $ZodString.init(inst, def);
});
var $ZodGUID = /* @__PURE__ */ $constructor("$ZodGUID", (inst, def) => {
  def.pattern ?? (def.pattern = guid);
  $ZodStringFormat.init(inst, def);
});
var $ZodUUID = /* @__PURE__ */ $constructor("$ZodUUID", (inst, def) => {
  if (def.version) {
    const versionMap = {
      v1: 1,
      v2: 2,
      v3: 3,
      v4: 4,
      v5: 5,
      v6: 6,
      v7: 7,
      v8: 8
    };
    const v = versionMap[def.version];
    if (v === undefined)
      throw new Error(`Invalid UUID version: "${def.version}"`);
    def.pattern ?? (def.pattern = uuid(v));
  } else
    def.pattern ?? (def.pattern = uuid());
  $ZodStringFormat.init(inst, def);
});
var $ZodEmail = /* @__PURE__ */ $constructor("$ZodEmail", (inst, def) => {
  def.pattern ?? (def.pattern = email);
  $ZodStringFormat.init(inst, def);
});
var $ZodURL = /* @__PURE__ */ $constructor("$ZodURL", (inst, def) => {
  $ZodStringFormat.init(inst, def);
  inst._zod.check = (payload) => {
    try {
      const orig = payload.value;
      const url = new URL(orig);
      const href = url.href;
      if (def.hostname) {
        def.hostname.lastIndex = 0;
        if (!def.hostname.test(url.hostname)) {
          payload.issues.push({
            code: "invalid_format",
            format: "url",
            note: "Invalid hostname",
            pattern: hostname.source,
            input: payload.value,
            inst,
            continue: !def.abort
          });
        }
      }
      if (def.protocol) {
        def.protocol.lastIndex = 0;
        if (!def.protocol.test(url.protocol.endsWith(":") ? url.protocol.slice(0, -1) : url.protocol)) {
          payload.issues.push({
            code: "invalid_format",
            format: "url",
            note: "Invalid protocol",
            pattern: def.protocol.source,
            input: payload.value,
            inst,
            continue: !def.abort
          });
        }
      }
      if (!orig.endsWith("/") && href.endsWith("/")) {
        payload.value = href.slice(0, -1);
      } else {
        payload.value = href;
      }
      return;
    } catch (_) {
      payload.issues.push({
        code: "invalid_format",
        format: "url",
        input: payload.value,
        inst,
        continue: !def.abort
      });
    }
  };
});
var $ZodEmoji = /* @__PURE__ */ $constructor("$ZodEmoji", (inst, def) => {
  def.pattern ?? (def.pattern = emoji());
  $ZodStringFormat.init(inst, def);
});
var $ZodNanoID = /* @__PURE__ */ $constructor("$ZodNanoID", (inst, def) => {
  def.pattern ?? (def.pattern = nanoid);
  $ZodStringFormat.init(inst, def);
});
var $ZodCUID = /* @__PURE__ */ $constructor("$ZodCUID", (inst, def) => {
  def.pattern ?? (def.pattern = cuid);
  $ZodStringFormat.init(inst, def);
});
var $ZodCUID2 = /* @__PURE__ */ $constructor("$ZodCUID2", (inst, def) => {
  def.pattern ?? (def.pattern = cuid2);
  $ZodStringFormat.init(inst, def);
});
var $ZodULID = /* @__PURE__ */ $constructor("$ZodULID", (inst, def) => {
  def.pattern ?? (def.pattern = ulid);
  $ZodStringFormat.init(inst, def);
});
var $ZodXID = /* @__PURE__ */ $constructor("$ZodXID", (inst, def) => {
  def.pattern ?? (def.pattern = xid);
  $ZodStringFormat.init(inst, def);
});
var $ZodKSUID = /* @__PURE__ */ $constructor("$ZodKSUID", (inst, def) => {
  def.pattern ?? (def.pattern = ksuid);
  $ZodStringFormat.init(inst, def);
});
var $ZodISODateTime = /* @__PURE__ */ $constructor("$ZodISODateTime", (inst, def) => {
  def.pattern ?? (def.pattern = datetime(def));
  $ZodStringFormat.init(inst, def);
});
var $ZodISODate = /* @__PURE__ */ $constructor("$ZodISODate", (inst, def) => {
  def.pattern ?? (def.pattern = date);
  $ZodStringFormat.init(inst, def);
});
var $ZodISOTime = /* @__PURE__ */ $constructor("$ZodISOTime", (inst, def) => {
  def.pattern ?? (def.pattern = time(def));
  $ZodStringFormat.init(inst, def);
});
var $ZodISODuration = /* @__PURE__ */ $constructor("$ZodISODuration", (inst, def) => {
  def.pattern ?? (def.pattern = duration);
  $ZodStringFormat.init(inst, def);
});
var $ZodIPv4 = /* @__PURE__ */ $constructor("$ZodIPv4", (inst, def) => {
  def.pattern ?? (def.pattern = ipv4);
  $ZodStringFormat.init(inst, def);
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.format = `ipv4`;
  });
});
var $ZodIPv6 = /* @__PURE__ */ $constructor("$ZodIPv6", (inst, def) => {
  def.pattern ?? (def.pattern = ipv6);
  $ZodStringFormat.init(inst, def);
  inst._zod.onattach.push((inst) => {
    const bag = inst._zod.bag;
    bag.format = `ipv6`;
  });
  inst._zod.check = (payload) => {
    try {
      new URL(`http://[${payload.value}]`);
    } catch {
      payload.issues.push({
        code: "invalid_format",
        format: "ipv6",
        input: payload.value,
        inst,
        continue: !def.abort
      });
    }
  };
});
var $ZodCIDRv4 = /* @__PURE__ */ $constructor("$ZodCIDRv4", (inst, def) => {
  def.pattern ?? (def.pattern = cidrv4);
  $ZodStringFormat.init(inst, def);
});
var $ZodCIDRv6 = /* @__PURE__ */ $constructor("$ZodCIDRv6", (inst, def) => {
  def.pattern ?? (def.pattern = cidrv6);
  $ZodStringFormat.init(inst, def);
  inst._zod.check = (payload) => {
    const [address, prefix] = payload.value.split("/");
    try {
      if (!prefix)
        throw new Error;
      const prefixNum = Number(prefix);
      if (`${prefixNum}` !== prefix)
        throw new Error;
      if (prefixNum < 0 || prefixNum > 128)
        throw new Error;
      new URL(`http://[${address}]`);
    } catch {
      payload.issues.push({
        code: "invalid_format",
        format: "cidrv6",
        input: payload.value,
        inst,
        continue: !def.abort
      });
    }
  };
});
function isValidBase64(data) {
  if (data === "")
    return true;
  if (data.length % 4 !== 0)
    return false;
  try {
    atob(data);
    return true;
  } catch {
    return false;
  }
}
var $ZodBase64 = /* @__PURE__ */ $constructor("$ZodBase64", (inst, def) => {
  def.pattern ?? (def.pattern = base64);
  $ZodStringFormat.init(inst, def);
  inst._zod.onattach.push((inst) => {
    inst._zod.bag.contentEncoding = "base64";
  });
  inst._zod.check = (payload) => {
    if (isValidBase64(payload.value))
      return;
    payload.issues.push({
      code: "invalid_format",
      format: "base64",
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
function isValidBase64URL(data) {
  if (!base64url.test(data))
    return false;
  const base64 = data.replace(/[-_]/g, (c) => c === "-" ? "+" : "/");
  const padded = base64.padEnd(Math.ceil(base64.length / 4) * 4, "=");
  return isValidBase64(padded);
}
var $ZodBase64URL = /* @__PURE__ */ $constructor("$ZodBase64URL", (inst, def) => {
  def.pattern ?? (def.pattern = base64url);
  $ZodStringFormat.init(inst, def);
  inst._zod.onattach.push((inst) => {
    inst._zod.bag.contentEncoding = "base64url";
  });
  inst._zod.check = (payload) => {
    if (isValidBase64URL(payload.value))
      return;
    payload.issues.push({
      code: "invalid_format",
      format: "base64url",
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodE164 = /* @__PURE__ */ $constructor("$ZodE164", (inst, def) => {
  def.pattern ?? (def.pattern = e164);
  $ZodStringFormat.init(inst, def);
});
function isValidJWT(token, algorithm = null) {
  try {
    const tokensParts = token.split(".");
    if (tokensParts.length !== 3)
      return false;
    const [header] = tokensParts;
    if (!header)
      return false;
    const parsedHeader = JSON.parse(atob(header));
    if ("typ" in parsedHeader && parsedHeader?.typ !== "JWT")
      return false;
    if (!parsedHeader.alg)
      return false;
    if (algorithm && (!("alg" in parsedHeader) || parsedHeader.alg !== algorithm))
      return false;
    return true;
  } catch {
    return false;
  }
}
var $ZodJWT = /* @__PURE__ */ $constructor("$ZodJWT", (inst, def) => {
  $ZodStringFormat.init(inst, def);
  inst._zod.check = (payload) => {
    if (isValidJWT(payload.value, def.alg))
      return;
    payload.issues.push({
      code: "invalid_format",
      format: "jwt",
      input: payload.value,
      inst,
      continue: !def.abort
    });
  };
});
var $ZodNumber = /* @__PURE__ */ $constructor("$ZodNumber", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.pattern = inst._zod.bag.pattern ?? number;
  inst._zod.parse = (payload, _ctx) => {
    if (def.coerce)
      try {
        payload.value = Number(payload.value);
      } catch (_) {}
    const input = payload.value;
    if (typeof input === "number" && !Number.isNaN(input) && Number.isFinite(input)) {
      return payload;
    }
    const received = typeof input === "number" ? Number.isNaN(input) ? "NaN" : !Number.isFinite(input) ? "Infinity" : undefined : undefined;
    payload.issues.push({
      expected: "number",
      code: "invalid_type",
      input,
      inst,
      ...received ? { received } : {}
    });
    return payload;
  };
});
var $ZodNumberFormat = /* @__PURE__ */ $constructor("$ZodNumber", (inst, def) => {
  $ZodCheckNumberFormat.init(inst, def);
  $ZodNumber.init(inst, def);
});
var $ZodBoolean = /* @__PURE__ */ $constructor("$ZodBoolean", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.pattern = boolean;
  inst._zod.parse = (payload, _ctx) => {
    if (def.coerce)
      try {
        payload.value = Boolean(payload.value);
      } catch (_) {}
    const input = payload.value;
    if (typeof input === "boolean")
      return payload;
    payload.issues.push({
      expected: "boolean",
      code: "invalid_type",
      input,
      inst
    });
    return payload;
  };
});
var $ZodUnknown = /* @__PURE__ */ $constructor("$ZodUnknown", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.parse = (payload) => payload;
});
var $ZodNever = /* @__PURE__ */ $constructor("$ZodNever", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.parse = (payload, _ctx) => {
    payload.issues.push({
      expected: "never",
      code: "invalid_type",
      input: payload.value,
      inst
    });
    return payload;
  };
});
function handleArrayResult(result, final, index) {
  if (result.issues.length) {
    final.issues.push(...prefixIssues(index, result.issues));
  }
  final.value[index] = result.value;
}
var $ZodArray = /* @__PURE__ */ $constructor("$ZodArray", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.parse = (payload, ctx) => {
    const input = payload.value;
    if (!Array.isArray(input)) {
      payload.issues.push({
        expected: "array",
        code: "invalid_type",
        input,
        inst
      });
      return payload;
    }
    payload.value = Array(input.length);
    const proms = [];
    for (let i = 0;i < input.length; i++) {
      const item = input[i];
      const result = def.element._zod.run({
        value: item,
        issues: []
      }, ctx);
      if (result instanceof Promise) {
        proms.push(result.then((result) => handleArrayResult(result, payload, i)));
      } else {
        handleArrayResult(result, payload, i);
      }
    }
    if (proms.length) {
      return Promise.all(proms).then(() => payload);
    }
    return payload;
  };
});
function handleObjectResult(result, final, key) {
  if (result.issues.length) {
    final.issues.push(...prefixIssues(key, result.issues));
  }
  final.value[key] = result.value;
}
function handleOptionalObjectResult(result, final, key, input) {
  if (result.issues.length) {
    if (input[key] === undefined) {
      if (key in input) {
        final.value[key] = undefined;
      } else {
        final.value[key] = result.value;
      }
    } else {
      final.issues.push(...prefixIssues(key, result.issues));
    }
  } else if (result.value === undefined) {
    if (key in input)
      final.value[key] = undefined;
  } else {
    final.value[key] = result.value;
  }
}
var $ZodObject = /* @__PURE__ */ $constructor("$ZodObject", (inst, def) => {
  $ZodType.init(inst, def);
  const _normalized = cached(() => {
    const keys = Object.keys(def.shape);
    for (const k of keys) {
      if (!(def.shape[k] instanceof $ZodType)) {
        throw new Error(`Invalid element at key "${k}": expected a Zod schema`);
      }
    }
    const okeys = optionalKeys(def.shape);
    return {
      shape: def.shape,
      keys,
      keySet: new Set(keys),
      numKeys: keys.length,
      optionalKeys: new Set(okeys)
    };
  });
  defineLazy(inst._zod, "propValues", () => {
    const shape = def.shape;
    const propValues = {};
    for (const key in shape) {
      const field = shape[key]._zod;
      if (field.values) {
        propValues[key] ?? (propValues[key] = new Set);
        for (const v of field.values)
          propValues[key].add(v);
      }
    }
    return propValues;
  });
  const generateFastpass = (shape) => {
    const doc = new Doc(["shape", "payload", "ctx"]);
    const normalized = _normalized.value;
    const parseStr = (key) => {
      const k = esc(key);
      return `shape[${k}]._zod.run({ value: input[${k}], issues: [] }, ctx)`;
    };
    doc.write(`const input = payload.value;`);
    const ids = Object.create(null);
    let counter = 0;
    for (const key of normalized.keys) {
      ids[key] = `key_${counter++}`;
    }
    doc.write(`const newResult = {}`);
    for (const key of normalized.keys) {
      if (normalized.optionalKeys.has(key)) {
        const id = ids[key];
        doc.write(`const ${id} = ${parseStr(key)};`);
        const k = esc(key);
        doc.write(`
        if (${id}.issues.length) {
          if (input[${k}] === undefined) {
            if (${k} in input) {
              newResult[${k}] = undefined;
            }
          } else {
            payload.issues = payload.issues.concat(
              ${id}.issues.map((iss) => ({
                ...iss,
                path: iss.path ? [${k}, ...iss.path] : [${k}],
              }))
            );
          }
        } else if (${id}.value === undefined) {
          if (${k} in input) newResult[${k}] = undefined;
        } else {
          newResult[${k}] = ${id}.value;
        }
        `);
      } else {
        const id = ids[key];
        doc.write(`const ${id} = ${parseStr(key)};`);
        doc.write(`
          if (${id}.issues.length) payload.issues = payload.issues.concat(${id}.issues.map(iss => ({
            ...iss,
            path: iss.path ? [${esc(key)}, ...iss.path] : [${esc(key)}]
          })));`);
        doc.write(`newResult[${esc(key)}] = ${id}.value`);
      }
    }
    doc.write(`payload.value = newResult;`);
    doc.write(`return payload;`);
    const fn = doc.compile();
    return (payload, ctx) => fn(shape, payload, ctx);
  };
  let fastpass;
  const isObject2 = isObject;
  const jit = !globalConfig.jitless;
  const allowsEval2 = allowsEval;
  const fastEnabled = jit && allowsEval2.value;
  const catchall = def.catchall;
  let value;
  inst._zod.parse = (payload, ctx) => {
    value ?? (value = _normalized.value);
    const input = payload.value;
    if (!isObject2(input)) {
      payload.issues.push({
        expected: "object",
        code: "invalid_type",
        input,
        inst
      });
      return payload;
    }
    const proms = [];
    if (jit && fastEnabled && ctx?.async === false && ctx.jitless !== true) {
      if (!fastpass)
        fastpass = generateFastpass(def.shape);
      payload = fastpass(payload, ctx);
    } else {
      payload.value = {};
      const shape = value.shape;
      for (const key of value.keys) {
        const el = shape[key];
        const r = el._zod.run({ value: input[key], issues: [] }, ctx);
        const isOptional = el._zod.optin === "optional" && el._zod.optout === "optional";
        if (r instanceof Promise) {
          proms.push(r.then((r) => isOptional ? handleOptionalObjectResult(r, payload, key, input) : handleObjectResult(r, payload, key)));
        } else if (isOptional) {
          handleOptionalObjectResult(r, payload, key, input);
        } else {
          handleObjectResult(r, payload, key);
        }
      }
    }
    if (!catchall) {
      return proms.length ? Promise.all(proms).then(() => payload) : payload;
    }
    const unrecognized = [];
    const keySet = value.keySet;
    const _catchall = catchall._zod;
    const t = _catchall.def.type;
    for (const key of Object.keys(input)) {
      if (keySet.has(key))
        continue;
      if (t === "never") {
        unrecognized.push(key);
        continue;
      }
      const r = _catchall.run({ value: input[key], issues: [] }, ctx);
      if (r instanceof Promise) {
        proms.push(r.then((r) => handleObjectResult(r, payload, key)));
      } else {
        handleObjectResult(r, payload, key);
      }
    }
    if (unrecognized.length) {
      payload.issues.push({
        code: "unrecognized_keys",
        keys: unrecognized,
        input,
        inst
      });
    }
    if (!proms.length)
      return payload;
    return Promise.all(proms).then(() => {
      return payload;
    });
  };
});
function handleUnionResults(results, final, inst, ctx) {
  for (const result of results) {
    if (result.issues.length === 0) {
      final.value = result.value;
      return final;
    }
  }
  final.issues.push({
    code: "invalid_union",
    input: final.value,
    inst,
    errors: results.map((result) => result.issues.map((iss) => finalizeIssue(iss, ctx, config())))
  });
  return final;
}
var $ZodUnion = /* @__PURE__ */ $constructor("$ZodUnion", (inst, def) => {
  $ZodType.init(inst, def);
  defineLazy(inst._zod, "optin", () => def.options.some((o) => o._zod.optin === "optional") ? "optional" : undefined);
  defineLazy(inst._zod, "optout", () => def.options.some((o) => o._zod.optout === "optional") ? "optional" : undefined);
  defineLazy(inst._zod, "values", () => {
    if (def.options.every((o) => o._zod.values)) {
      return new Set(def.options.flatMap((option) => Array.from(option._zod.values)));
    }
    return;
  });
  defineLazy(inst._zod, "pattern", () => {
    if (def.options.every((o) => o._zod.pattern)) {
      const patterns = def.options.map((o) => o._zod.pattern);
      return new RegExp(`^(${patterns.map((p) => cleanRegex(p.source)).join("|")})$`);
    }
    return;
  });
  inst._zod.parse = (payload, ctx) => {
    let async = false;
    const results = [];
    for (const option of def.options) {
      const result = option._zod.run({
        value: payload.value,
        issues: []
      }, ctx);
      if (result instanceof Promise) {
        results.push(result);
        async = true;
      } else {
        if (result.issues.length === 0)
          return result;
        results.push(result);
      }
    }
    if (!async)
      return handleUnionResults(results, payload, inst, ctx);
    return Promise.all(results).then((results) => {
      return handleUnionResults(results, payload, inst, ctx);
    });
  };
});
var $ZodIntersection = /* @__PURE__ */ $constructor("$ZodIntersection", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.parse = (payload, ctx) => {
    const input = payload.value;
    const left = def.left._zod.run({ value: input, issues: [] }, ctx);
    const right = def.right._zod.run({ value: input, issues: [] }, ctx);
    const async = left instanceof Promise || right instanceof Promise;
    if (async) {
      return Promise.all([left, right]).then(([left, right]) => {
        return handleIntersectionResults(payload, left, right);
      });
    }
    return handleIntersectionResults(payload, left, right);
  };
});
function mergeValues(a, b) {
  if (a === b) {
    return { valid: true, data: a };
  }
  if (a instanceof Date && b instanceof Date && +a === +b) {
    return { valid: true, data: a };
  }
  if (isPlainObject(a) && isPlainObject(b)) {
    const bKeys = Object.keys(b);
    const sharedKeys = Object.keys(a).filter((key) => bKeys.indexOf(key) !== -1);
    const newObj = { ...a, ...b };
    for (const key of sharedKeys) {
      const sharedValue = mergeValues(a[key], b[key]);
      if (!sharedValue.valid) {
        return {
          valid: false,
          mergeErrorPath: [key, ...sharedValue.mergeErrorPath]
        };
      }
      newObj[key] = sharedValue.data;
    }
    return { valid: true, data: newObj };
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) {
      return { valid: false, mergeErrorPath: [] };
    }
    const newArray = [];
    for (let index = 0;index < a.length; index++) {
      const itemA = a[index];
      const itemB = b[index];
      const sharedValue = mergeValues(itemA, itemB);
      if (!sharedValue.valid) {
        return {
          valid: false,
          mergeErrorPath: [index, ...sharedValue.mergeErrorPath]
        };
      }
      newArray.push(sharedValue.data);
    }
    return { valid: true, data: newArray };
  }
  return { valid: false, mergeErrorPath: [] };
}
function handleIntersectionResults(result, left, right) {
  if (left.issues.length) {
    result.issues.push(...left.issues);
  }
  if (right.issues.length) {
    result.issues.push(...right.issues);
  }
  if (aborted(result))
    return result;
  const merged = mergeValues(left.value, right.value);
  if (!merged.valid) {
    throw new Error(`Unmergable intersection. Error path: ` + `${JSON.stringify(merged.mergeErrorPath)}`);
  }
  result.value = merged.data;
  return result;
}
var $ZodRecord = /* @__PURE__ */ $constructor("$ZodRecord", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.parse = (payload, ctx) => {
    const input = payload.value;
    if (!isPlainObject(input)) {
      payload.issues.push({
        expected: "record",
        code: "invalid_type",
        input,
        inst
      });
      return payload;
    }
    const proms = [];
    if (def.keyType._zod.values) {
      const values = def.keyType._zod.values;
      payload.value = {};
      for (const key of values) {
        if (typeof key === "string" || typeof key === "number" || typeof key === "symbol") {
          const result = def.valueType._zod.run({ value: input[key], issues: [] }, ctx);
          if (result instanceof Promise) {
            proms.push(result.then((result) => {
              if (result.issues.length) {
                payload.issues.push(...prefixIssues(key, result.issues));
              }
              payload.value[key] = result.value;
            }));
          } else {
            if (result.issues.length) {
              payload.issues.push(...prefixIssues(key, result.issues));
            }
            payload.value[key] = result.value;
          }
        }
      }
      let unrecognized;
      for (const key in input) {
        if (!values.has(key)) {
          unrecognized = unrecognized ?? [];
          unrecognized.push(key);
        }
      }
      if (unrecognized && unrecognized.length > 0) {
        payload.issues.push({
          code: "unrecognized_keys",
          input,
          inst,
          keys: unrecognized
        });
      }
    } else {
      payload.value = {};
      for (const key of Reflect.ownKeys(input)) {
        if (key === "__proto__")
          continue;
        const keyResult = def.keyType._zod.run({ value: key, issues: [] }, ctx);
        if (keyResult instanceof Promise) {
          throw new Error("Async schemas not supported in object keys currently");
        }
        if (keyResult.issues.length) {
          payload.issues.push({
            origin: "record",
            code: "invalid_key",
            issues: keyResult.issues.map((iss) => finalizeIssue(iss, ctx, config())),
            input: key,
            path: [key],
            inst
          });
          payload.value[keyResult.value] = keyResult.value;
          continue;
        }
        const result = def.valueType._zod.run({ value: input[key], issues: [] }, ctx);
        if (result instanceof Promise) {
          proms.push(result.then((result) => {
            if (result.issues.length) {
              payload.issues.push(...prefixIssues(key, result.issues));
            }
            payload.value[keyResult.value] = result.value;
          }));
        } else {
          if (result.issues.length) {
            payload.issues.push(...prefixIssues(key, result.issues));
          }
          payload.value[keyResult.value] = result.value;
        }
      }
    }
    if (proms.length) {
      return Promise.all(proms).then(() => payload);
    }
    return payload;
  };
});
var $ZodEnum = /* @__PURE__ */ $constructor("$ZodEnum", (inst, def) => {
  $ZodType.init(inst, def);
  const values = getEnumValues(def.entries);
  inst._zod.values = new Set(values);
  inst._zod.pattern = new RegExp(`^(${values.filter((k) => propertyKeyTypes.has(typeof k)).map((o) => typeof o === "string" ? escapeRegex(o) : o.toString()).join("|")})$`);
  inst._zod.parse = (payload, _ctx) => {
    const input = payload.value;
    if (inst._zod.values.has(input)) {
      return payload;
    }
    payload.issues.push({
      code: "invalid_value",
      values,
      input,
      inst
    });
    return payload;
  };
});
var $ZodLiteral = /* @__PURE__ */ $constructor("$ZodLiteral", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.values = new Set(def.values);
  inst._zod.pattern = new RegExp(`^(${def.values.map((o) => typeof o === "string" ? escapeRegex(o) : o ? o.toString() : String(o)).join("|")})$`);
  inst._zod.parse = (payload, _ctx) => {
    const input = payload.value;
    if (inst._zod.values.has(input)) {
      return payload;
    }
    payload.issues.push({
      code: "invalid_value",
      values: def.values,
      input,
      inst
    });
    return payload;
  };
});
var $ZodTransform = /* @__PURE__ */ $constructor("$ZodTransform", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.parse = (payload, _ctx) => {
    const _out = def.transform(payload.value, payload);
    if (_ctx.async) {
      const output = _out instanceof Promise ? _out : Promise.resolve(_out);
      return output.then((output) => {
        payload.value = output;
        return payload;
      });
    }
    if (_out instanceof Promise) {
      throw new $ZodAsyncError;
    }
    payload.value = _out;
    return payload;
  };
});
var $ZodOptional = /* @__PURE__ */ $constructor("$ZodOptional", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.optin = "optional";
  inst._zod.optout = "optional";
  defineLazy(inst._zod, "values", () => {
    return def.innerType._zod.values ? new Set([...def.innerType._zod.values, undefined]) : undefined;
  });
  defineLazy(inst._zod, "pattern", () => {
    const pattern = def.innerType._zod.pattern;
    return pattern ? new RegExp(`^(${cleanRegex(pattern.source)})?$`) : undefined;
  });
  inst._zod.parse = (payload, ctx) => {
    if (def.innerType._zod.optin === "optional") {
      return def.innerType._zod.run(payload, ctx);
    }
    if (payload.value === undefined) {
      return payload;
    }
    return def.innerType._zod.run(payload, ctx);
  };
});
var $ZodNullable = /* @__PURE__ */ $constructor("$ZodNullable", (inst, def) => {
  $ZodType.init(inst, def);
  defineLazy(inst._zod, "optin", () => def.innerType._zod.optin);
  defineLazy(inst._zod, "optout", () => def.innerType._zod.optout);
  defineLazy(inst._zod, "pattern", () => {
    const pattern = def.innerType._zod.pattern;
    return pattern ? new RegExp(`^(${cleanRegex(pattern.source)}|null)$`) : undefined;
  });
  defineLazy(inst._zod, "values", () => {
    return def.innerType._zod.values ? new Set([...def.innerType._zod.values, null]) : undefined;
  });
  inst._zod.parse = (payload, ctx) => {
    if (payload.value === null)
      return payload;
    return def.innerType._zod.run(payload, ctx);
  };
});
var $ZodDefault = /* @__PURE__ */ $constructor("$ZodDefault", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.optin = "optional";
  defineLazy(inst._zod, "values", () => def.innerType._zod.values);
  inst._zod.parse = (payload, ctx) => {
    if (payload.value === undefined) {
      payload.value = def.defaultValue;
      return payload;
    }
    const result = def.innerType._zod.run(payload, ctx);
    if (result instanceof Promise) {
      return result.then((result) => handleDefaultResult(result, def));
    }
    return handleDefaultResult(result, def);
  };
});
function handleDefaultResult(payload, def) {
  if (payload.value === undefined) {
    payload.value = def.defaultValue;
  }
  return payload;
}
var $ZodPrefault = /* @__PURE__ */ $constructor("$ZodPrefault", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.optin = "optional";
  defineLazy(inst._zod, "values", () => def.innerType._zod.values);
  inst._zod.parse = (payload, ctx) => {
    if (payload.value === undefined) {
      payload.value = def.defaultValue;
    }
    return def.innerType._zod.run(payload, ctx);
  };
});
var $ZodNonOptional = /* @__PURE__ */ $constructor("$ZodNonOptional", (inst, def) => {
  $ZodType.init(inst, def);
  defineLazy(inst._zod, "values", () => {
    const v = def.innerType._zod.values;
    return v ? new Set([...v].filter((x) => x !== undefined)) : undefined;
  });
  inst._zod.parse = (payload, ctx) => {
    const result = def.innerType._zod.run(payload, ctx);
    if (result instanceof Promise) {
      return result.then((result) => handleNonOptionalResult(result, inst));
    }
    return handleNonOptionalResult(result, inst);
  };
});
function handleNonOptionalResult(payload, inst) {
  if (!payload.issues.length && payload.value === undefined) {
    payload.issues.push({
      code: "invalid_type",
      expected: "nonoptional",
      input: payload.value,
      inst
    });
  }
  return payload;
}
var $ZodCatch = /* @__PURE__ */ $constructor("$ZodCatch", (inst, def) => {
  $ZodType.init(inst, def);
  inst._zod.optin = "optional";
  defineLazy(inst._zod, "optout", () => def.innerType._zod.optout);
  defineLazy(inst._zod, "values", () => def.innerType._zod.values);
  inst._zod.parse = (payload, ctx) => {
    const result = def.innerType._zod.run(payload, ctx);
    if (result instanceof Promise) {
      return result.then((result) => {
        payload.value = result.value;
        if (result.issues.length) {
          payload.value = def.catchValue({
            ...payload,
            error: {
              issues: result.issues.map((iss) => finalizeIssue(iss, ctx, config()))
            },
            input: payload.value
          });
          payload.issues = [];
        }
        return payload;
      });
    }
    payload.value = result.value;
    if (result.issues.length) {
      payload.value = def.catchValue({
        ...payload,
        error: {
          issues: result.issues.map((iss) => finalizeIssue(iss, ctx, config()))
        },
        input: payload.value
      });
      payload.issues = [];
    }
    return payload;
  };
});
var $ZodPipe = /* @__PURE__ */ $constructor("$ZodPipe", (inst, def) => {
  $ZodType.init(inst, def);
  defineLazy(inst._zod, "values", () => def.in._zod.values);
  defineLazy(inst._zod, "optin", () => def.in._zod.optin);
  defineLazy(inst._zod, "optout", () => def.out._zod.optout);
  inst._zod.parse = (payload, ctx) => {
    const left = def.in._zod.run(payload, ctx);
    if (left instanceof Promise) {
      return left.then((left) => handlePipeResult(left, def, ctx));
    }
    return handlePipeResult(left, def, ctx);
  };
});
function handlePipeResult(left, def, ctx) {
  if (aborted(left)) {
    return left;
  }
  return def.out._zod.run({ value: left.value, issues: left.issues }, ctx);
}
var $ZodReadonly = /* @__PURE__ */ $constructor("$ZodReadonly", (inst, def) => {
  $ZodType.init(inst, def);
  defineLazy(inst._zod, "propValues", () => def.innerType._zod.propValues);
  defineLazy(inst._zod, "values", () => def.innerType._zod.values);
  defineLazy(inst._zod, "optin", () => def.innerType._zod.optin);
  defineLazy(inst._zod, "optout", () => def.innerType._zod.optout);
  inst._zod.parse = (payload, ctx) => {
    const result = def.innerType._zod.run(payload, ctx);
    if (result instanceof Promise) {
      return result.then(handleReadonlyResult);
    }
    return handleReadonlyResult(result);
  };
});
function handleReadonlyResult(payload) {
  payload.value = Object.freeze(payload.value);
  return payload;
}
var $ZodCustom = /* @__PURE__ */ $constructor("$ZodCustom", (inst, def) => {
  $ZodCheck.init(inst, def);
  $ZodType.init(inst, def);
  inst._zod.parse = (payload, _) => {
    return payload;
  };
  inst._zod.check = (payload) => {
    const input = payload.value;
    const r = def.fn(input);
    if (r instanceof Promise) {
      return r.then((r) => handleRefineResult(r, payload, input, inst));
    }
    handleRefineResult(r, payload, input, inst);
    return;
  };
});
function handleRefineResult(result, payload, input, inst) {
  if (!result) {
    const _iss = {
      code: "custom",
      input,
      inst,
      path: [...inst._zod.def.path ?? []],
      continue: !inst._zod.def.abort
    };
    if (inst._zod.def.params)
      _iss.params = inst._zod.def.params;
    payload.issues.push(issue(_iss));
  }
}
// node_modules/zod/v4/locales/en.js
var parsedType = (data) => {
  const t = typeof data;
  switch (t) {
    case "number": {
      return Number.isNaN(data) ? "NaN" : "number";
    }
    case "object": {
      if (Array.isArray(data)) {
        return "array";
      }
      if (data === null) {
        return "null";
      }
      if (Object.getPrototypeOf(data) !== Object.prototype && data.constructor) {
        return data.constructor.name;
      }
    }
  }
  return t;
};
var error = () => {
  const Sizable = {
    string: { unit: "characters", verb: "to have" },
    file: { unit: "bytes", verb: "to have" },
    array: { unit: "items", verb: "to have" },
    set: { unit: "items", verb: "to have" }
  };
  function getSizing(origin) {
    return Sizable[origin] ?? null;
  }
  const Nouns = {
    regex: "input",
    email: "email address",
    url: "URL",
    emoji: "emoji",
    uuid: "UUID",
    uuidv4: "UUIDv4",
    uuidv6: "UUIDv6",
    nanoid: "nanoid",
    guid: "GUID",
    cuid: "cuid",
    cuid2: "cuid2",
    ulid: "ULID",
    xid: "XID",
    ksuid: "KSUID",
    datetime: "ISO datetime",
    date: "ISO date",
    time: "ISO time",
    duration: "ISO duration",
    ipv4: "IPv4 address",
    ipv6: "IPv6 address",
    cidrv4: "IPv4 range",
    cidrv6: "IPv6 range",
    base64: "base64-encoded string",
    base64url: "base64url-encoded string",
    json_string: "JSON string",
    e164: "E.164 number",
    jwt: "JWT",
    template_literal: "input"
  };
  return (issue) => {
    switch (issue.code) {
      case "invalid_type":
        return `Invalid input: expected ${issue.expected}, received ${parsedType(issue.input)}`;
      case "invalid_value":
        if (issue.values.length === 1)
          return `Invalid input: expected ${stringifyPrimitive(issue.values[0])}`;
        return `Invalid option: expected one of ${joinValues(issue.values, "|")}`;
      case "too_big": {
        const adj = issue.inclusive ? "<=" : "<";
        const sizing = getSizing(issue.origin);
        if (sizing)
          return `Too big: expected ${issue.origin ?? "value"} to have ${adj}${issue.maximum.toString()} ${sizing.unit ?? "elements"}`;
        return `Too big: expected ${issue.origin ?? "value"} to be ${adj}${issue.maximum.toString()}`;
      }
      case "too_small": {
        const adj = issue.inclusive ? ">=" : ">";
        const sizing = getSizing(issue.origin);
        if (sizing) {
          return `Too small: expected ${issue.origin} to have ${adj}${issue.minimum.toString()} ${sizing.unit}`;
        }
        return `Too small: expected ${issue.origin} to be ${adj}${issue.minimum.toString()}`;
      }
      case "invalid_format": {
        const _issue = issue;
        if (_issue.format === "starts_with") {
          return `Invalid string: must start with "${_issue.prefix}"`;
        }
        if (_issue.format === "ends_with")
          return `Invalid string: must end with "${_issue.suffix}"`;
        if (_issue.format === "includes")
          return `Invalid string: must include "${_issue.includes}"`;
        if (_issue.format === "regex")
          return `Invalid string: must match pattern ${_issue.pattern}`;
        return `Invalid ${Nouns[_issue.format] ?? issue.format}`;
      }
      case "not_multiple_of":
        return `Invalid number: must be a multiple of ${issue.divisor}`;
      case "unrecognized_keys":
        return `Unrecognized key${issue.keys.length > 1 ? "s" : ""}: ${joinValues(issue.keys, ", ")}`;
      case "invalid_key":
        return `Invalid key in ${issue.origin}`;
      case "invalid_union":
        return "Invalid input";
      case "invalid_element":
        return `Invalid value in ${issue.origin}`;
      default:
        return `Invalid input`;
    }
  };
};
function en_default() {
  return {
    localeError: error()
  };
}
// node_modules/zod/v4/core/registries.js
var $output = Symbol("ZodOutput");
var $input = Symbol("ZodInput");

class $ZodRegistry {
  constructor() {
    this._map = new Map;
    this._idmap = new Map;
  }
  add(schema, ..._meta) {
    const meta = _meta[0];
    this._map.set(schema, meta);
    if (meta && typeof meta === "object" && "id" in meta) {
      if (this._idmap.has(meta.id)) {
        throw new Error(`ID ${meta.id} already exists in the registry`);
      }
      this._idmap.set(meta.id, schema);
    }
    return this;
  }
  clear() {
    this._map = new Map;
    this._idmap = new Map;
    return this;
  }
  remove(schema) {
    const meta = this._map.get(schema);
    if (meta && typeof meta === "object" && "id" in meta) {
      this._idmap.delete(meta.id);
    }
    this._map.delete(schema);
    return this;
  }
  get(schema) {
    const p = schema._zod.parent;
    if (p) {
      const pm = { ...this.get(p) ?? {} };
      delete pm.id;
      return { ...pm, ...this._map.get(schema) };
    }
    return this._map.get(schema);
  }
  has(schema) {
    return this._map.has(schema);
  }
}
function registry() {
  return new $ZodRegistry;
}
var globalRegistry = /* @__PURE__ */ registry();
// node_modules/zod/v4/core/api.js
function _string(Class, params) {
  return new Class({
    type: "string",
    ...normalizeParams(params)
  });
}
function _email(Class, params) {
  return new Class({
    type: "string",
    format: "email",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _guid(Class, params) {
  return new Class({
    type: "string",
    format: "guid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _uuid(Class, params) {
  return new Class({
    type: "string",
    format: "uuid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _uuidv4(Class, params) {
  return new Class({
    type: "string",
    format: "uuid",
    check: "string_format",
    abort: false,
    version: "v4",
    ...normalizeParams(params)
  });
}
function _uuidv6(Class, params) {
  return new Class({
    type: "string",
    format: "uuid",
    check: "string_format",
    abort: false,
    version: "v6",
    ...normalizeParams(params)
  });
}
function _uuidv7(Class, params) {
  return new Class({
    type: "string",
    format: "uuid",
    check: "string_format",
    abort: false,
    version: "v7",
    ...normalizeParams(params)
  });
}
function _url(Class, params) {
  return new Class({
    type: "string",
    format: "url",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _emoji2(Class, params) {
  return new Class({
    type: "string",
    format: "emoji",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _nanoid(Class, params) {
  return new Class({
    type: "string",
    format: "nanoid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _cuid(Class, params) {
  return new Class({
    type: "string",
    format: "cuid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _cuid2(Class, params) {
  return new Class({
    type: "string",
    format: "cuid2",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _ulid(Class, params) {
  return new Class({
    type: "string",
    format: "ulid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _xid(Class, params) {
  return new Class({
    type: "string",
    format: "xid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _ksuid(Class, params) {
  return new Class({
    type: "string",
    format: "ksuid",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _ipv4(Class, params) {
  return new Class({
    type: "string",
    format: "ipv4",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _ipv6(Class, params) {
  return new Class({
    type: "string",
    format: "ipv6",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _cidrv4(Class, params) {
  return new Class({
    type: "string",
    format: "cidrv4",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _cidrv6(Class, params) {
  return new Class({
    type: "string",
    format: "cidrv6",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _base64(Class, params) {
  return new Class({
    type: "string",
    format: "base64",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _base64url(Class, params) {
  return new Class({
    type: "string",
    format: "base64url",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _e164(Class, params) {
  return new Class({
    type: "string",
    format: "e164",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _jwt(Class, params) {
  return new Class({
    type: "string",
    format: "jwt",
    check: "string_format",
    abort: false,
    ...normalizeParams(params)
  });
}
function _isoDateTime(Class, params) {
  return new Class({
    type: "string",
    format: "datetime",
    check: "string_format",
    offset: false,
    local: false,
    precision: null,
    ...normalizeParams(params)
  });
}
function _isoDate(Class, params) {
  return new Class({
    type: "string",
    format: "date",
    check: "string_format",
    ...normalizeParams(params)
  });
}
function _isoTime(Class, params) {
  return new Class({
    type: "string",
    format: "time",
    check: "string_format",
    precision: null,
    ...normalizeParams(params)
  });
}
function _isoDuration(Class, params) {
  return new Class({
    type: "string",
    format: "duration",
    check: "string_format",
    ...normalizeParams(params)
  });
}
function _number(Class, params) {
  return new Class({
    type: "number",
    checks: [],
    ...normalizeParams(params)
  });
}
function _int(Class, params) {
  return new Class({
    type: "number",
    check: "number_format",
    abort: false,
    format: "safeint",
    ...normalizeParams(params)
  });
}
function _boolean(Class, params) {
  return new Class({
    type: "boolean",
    ...normalizeParams(params)
  });
}
function _unknown(Class) {
  return new Class({
    type: "unknown"
  });
}
function _never(Class, params) {
  return new Class({
    type: "never",
    ...normalizeParams(params)
  });
}
function _lt(value, params) {
  return new $ZodCheckLessThan({
    check: "less_than",
    ...normalizeParams(params),
    value,
    inclusive: false
  });
}
function _lte(value, params) {
  return new $ZodCheckLessThan({
    check: "less_than",
    ...normalizeParams(params),
    value,
    inclusive: true
  });
}
function _gt(value, params) {
  return new $ZodCheckGreaterThan({
    check: "greater_than",
    ...normalizeParams(params),
    value,
    inclusive: false
  });
}
function _gte(value, params) {
  return new $ZodCheckGreaterThan({
    check: "greater_than",
    ...normalizeParams(params),
    value,
    inclusive: true
  });
}
function _multipleOf(value, params) {
  return new $ZodCheckMultipleOf({
    check: "multiple_of",
    ...normalizeParams(params),
    value
  });
}
function _maxLength(maximum, params) {
  const ch = new $ZodCheckMaxLength({
    check: "max_length",
    ...normalizeParams(params),
    maximum
  });
  return ch;
}
function _minLength(minimum, params) {
  return new $ZodCheckMinLength({
    check: "min_length",
    ...normalizeParams(params),
    minimum
  });
}
function _length(length, params) {
  return new $ZodCheckLengthEquals({
    check: "length_equals",
    ...normalizeParams(params),
    length
  });
}
function _regex(pattern, params) {
  return new $ZodCheckRegex({
    check: "string_format",
    format: "regex",
    ...normalizeParams(params),
    pattern
  });
}
function _lowercase(params) {
  return new $ZodCheckLowerCase({
    check: "string_format",
    format: "lowercase",
    ...normalizeParams(params)
  });
}
function _uppercase(params) {
  return new $ZodCheckUpperCase({
    check: "string_format",
    format: "uppercase",
    ...normalizeParams(params)
  });
}
function _includes(includes, params) {
  return new $ZodCheckIncludes({
    check: "string_format",
    format: "includes",
    ...normalizeParams(params),
    includes
  });
}
function _startsWith(prefix, params) {
  return new $ZodCheckStartsWith({
    check: "string_format",
    format: "starts_with",
    ...normalizeParams(params),
    prefix
  });
}
function _endsWith(suffix, params) {
  return new $ZodCheckEndsWith({
    check: "string_format",
    format: "ends_with",
    ...normalizeParams(params),
    suffix
  });
}
function _overwrite(tx) {
  return new $ZodCheckOverwrite({
    check: "overwrite",
    tx
  });
}
function _normalize(form) {
  return _overwrite((input) => input.normalize(form));
}
function _trim() {
  return _overwrite((input) => input.trim());
}
function _toLowerCase() {
  return _overwrite((input) => input.toLowerCase());
}
function _toUpperCase() {
  return _overwrite((input) => input.toUpperCase());
}
function _array(Class, element, params) {
  return new Class({
    type: "array",
    element,
    ...normalizeParams(params)
  });
}
function _refine(Class, fn, _params) {
  const schema = new Class({
    type: "custom",
    check: "custom",
    fn,
    ...normalizeParams(_params)
  });
  return schema;
}
// node_modules/zod/v4/classic/iso.js
var ZodISODateTime = /* @__PURE__ */ $constructor("ZodISODateTime", (inst, def) => {
  $ZodISODateTime.init(inst, def);
  ZodStringFormat.init(inst, def);
});
function datetime2(params) {
  return _isoDateTime(ZodISODateTime, params);
}
var ZodISODate = /* @__PURE__ */ $constructor("ZodISODate", (inst, def) => {
  $ZodISODate.init(inst, def);
  ZodStringFormat.init(inst, def);
});
function date2(params) {
  return _isoDate(ZodISODate, params);
}
var ZodISOTime = /* @__PURE__ */ $constructor("ZodISOTime", (inst, def) => {
  $ZodISOTime.init(inst, def);
  ZodStringFormat.init(inst, def);
});
function time2(params) {
  return _isoTime(ZodISOTime, params);
}
var ZodISODuration = /* @__PURE__ */ $constructor("ZodISODuration", (inst, def) => {
  $ZodISODuration.init(inst, def);
  ZodStringFormat.init(inst, def);
});
function duration2(params) {
  return _isoDuration(ZodISODuration, params);
}

// node_modules/zod/v4/classic/errors.js
var initializer2 = (inst, issues) => {
  $ZodError.init(inst, issues);
  inst.name = "ZodError";
  Object.defineProperties(inst, {
    format: {
      value: (mapper) => formatError(inst, mapper)
    },
    flatten: {
      value: (mapper) => flattenError(inst, mapper)
    },
    addIssue: {
      value: (issue) => inst.issues.push(issue)
    },
    addIssues: {
      value: (issues) => inst.issues.push(...issues)
    },
    isEmpty: {
      get() {
        return inst.issues.length === 0;
      }
    }
  });
};
var ZodError = $constructor("ZodError", initializer2);
var ZodRealError = $constructor("ZodError", initializer2, {
  Parent: Error
});

// node_modules/zod/v4/classic/parse.js
var parse2 = /* @__PURE__ */ _parse(ZodRealError);
var parseAsync = /* @__PURE__ */ _parseAsync(ZodRealError);
var safeParse2 = /* @__PURE__ */ _safeParse(ZodRealError);
var safeParseAsync2 = /* @__PURE__ */ _safeParseAsync(ZodRealError);

// node_modules/zod/v4/classic/schemas.js
var ZodType = /* @__PURE__ */ $constructor("ZodType", (inst, def) => {
  $ZodType.init(inst, def);
  inst.def = def;
  Object.defineProperty(inst, "_def", { value: def });
  inst.check = (...checks) => {
    return inst.clone({
      ...def,
      checks: [
        ...def.checks ?? [],
        ...checks.map((ch) => typeof ch === "function" ? { _zod: { check: ch, def: { check: "custom" }, onattach: [] } } : ch)
      ]
    });
  };
  inst.clone = (def, params) => clone(inst, def, params);
  inst.brand = () => inst;
  inst.register = (reg, meta) => {
    reg.add(inst, meta);
    return inst;
  };
  inst.parse = (data, params) => parse2(inst, data, params, { callee: inst.parse });
  inst.safeParse = (data, params) => safeParse2(inst, data, params);
  inst.parseAsync = async (data, params) => parseAsync(inst, data, params, { callee: inst.parseAsync });
  inst.safeParseAsync = async (data, params) => safeParseAsync2(inst, data, params);
  inst.spa = inst.safeParseAsync;
  inst.refine = (check, params) => inst.check(refine(check, params));
  inst.superRefine = (refinement) => inst.check(superRefine(refinement));
  inst.overwrite = (fn) => inst.check(_overwrite(fn));
  inst.optional = () => optional(inst);
  inst.nullable = () => nullable(inst);
  inst.nullish = () => optional(nullable(inst));
  inst.nonoptional = (params) => nonoptional(inst, params);
  inst.array = () => array(inst);
  inst.or = (arg) => union([inst, arg]);
  inst.and = (arg) => intersection(inst, arg);
  inst.transform = (tx) => pipe(inst, transform(tx));
  inst.default = (def) => _default(inst, def);
  inst.prefault = (def) => prefault(inst, def);
  inst.catch = (params) => _catch(inst, params);
  inst.pipe = (target) => pipe(inst, target);
  inst.readonly = () => readonly(inst);
  inst.describe = (description) => {
    const cl = inst.clone();
    globalRegistry.add(cl, { description });
    return cl;
  };
  Object.defineProperty(inst, "description", {
    get() {
      return globalRegistry.get(inst)?.description;
    },
    configurable: true
  });
  inst.meta = (...args) => {
    if (args.length === 0) {
      return globalRegistry.get(inst);
    }
    const cl = inst.clone();
    globalRegistry.add(cl, args[0]);
    return cl;
  };
  inst.isOptional = () => inst.safeParse(undefined).success;
  inst.isNullable = () => inst.safeParse(null).success;
  return inst;
});
var _ZodString = /* @__PURE__ */ $constructor("_ZodString", (inst, def) => {
  $ZodString.init(inst, def);
  ZodType.init(inst, def);
  const bag = inst._zod.bag;
  inst.format = bag.format ?? null;
  inst.minLength = bag.minimum ?? null;
  inst.maxLength = bag.maximum ?? null;
  inst.regex = (...args) => inst.check(_regex(...args));
  inst.includes = (...args) => inst.check(_includes(...args));
  inst.startsWith = (...args) => inst.check(_startsWith(...args));
  inst.endsWith = (...args) => inst.check(_endsWith(...args));
  inst.min = (...args) => inst.check(_minLength(...args));
  inst.max = (...args) => inst.check(_maxLength(...args));
  inst.length = (...args) => inst.check(_length(...args));
  inst.nonempty = (...args) => inst.check(_minLength(1, ...args));
  inst.lowercase = (params) => inst.check(_lowercase(params));
  inst.uppercase = (params) => inst.check(_uppercase(params));
  inst.trim = () => inst.check(_trim());
  inst.normalize = (...args) => inst.check(_normalize(...args));
  inst.toLowerCase = () => inst.check(_toLowerCase());
  inst.toUpperCase = () => inst.check(_toUpperCase());
});
var ZodString = /* @__PURE__ */ $constructor("ZodString", (inst, def) => {
  $ZodString.init(inst, def);
  _ZodString.init(inst, def);
  inst.email = (params) => inst.check(_email(ZodEmail, params));
  inst.url = (params) => inst.check(_url(ZodURL, params));
  inst.jwt = (params) => inst.check(_jwt(ZodJWT, params));
  inst.emoji = (params) => inst.check(_emoji2(ZodEmoji, params));
  inst.guid = (params) => inst.check(_guid(ZodGUID, params));
  inst.uuid = (params) => inst.check(_uuid(ZodUUID, params));
  inst.uuidv4 = (params) => inst.check(_uuidv4(ZodUUID, params));
  inst.uuidv6 = (params) => inst.check(_uuidv6(ZodUUID, params));
  inst.uuidv7 = (params) => inst.check(_uuidv7(ZodUUID, params));
  inst.nanoid = (params) => inst.check(_nanoid(ZodNanoID, params));
  inst.guid = (params) => inst.check(_guid(ZodGUID, params));
  inst.cuid = (params) => inst.check(_cuid(ZodCUID, params));
  inst.cuid2 = (params) => inst.check(_cuid2(ZodCUID2, params));
  inst.ulid = (params) => inst.check(_ulid(ZodULID, params));
  inst.base64 = (params) => inst.check(_base64(ZodBase64, params));
  inst.base64url = (params) => inst.check(_base64url(ZodBase64URL, params));
  inst.xid = (params) => inst.check(_xid(ZodXID, params));
  inst.ksuid = (params) => inst.check(_ksuid(ZodKSUID, params));
  inst.ipv4 = (params) => inst.check(_ipv4(ZodIPv4, params));
  inst.ipv6 = (params) => inst.check(_ipv6(ZodIPv6, params));
  inst.cidrv4 = (params) => inst.check(_cidrv4(ZodCIDRv4, params));
  inst.cidrv6 = (params) => inst.check(_cidrv6(ZodCIDRv6, params));
  inst.e164 = (params) => inst.check(_e164(ZodE164, params));
  inst.datetime = (params) => inst.check(datetime2(params));
  inst.date = (params) => inst.check(date2(params));
  inst.time = (params) => inst.check(time2(params));
  inst.duration = (params) => inst.check(duration2(params));
});
function string2(params) {
  return _string(ZodString, params);
}
var ZodStringFormat = /* @__PURE__ */ $constructor("ZodStringFormat", (inst, def) => {
  $ZodStringFormat.init(inst, def);
  _ZodString.init(inst, def);
});
var ZodEmail = /* @__PURE__ */ $constructor("ZodEmail", (inst, def) => {
  $ZodEmail.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodGUID = /* @__PURE__ */ $constructor("ZodGUID", (inst, def) => {
  $ZodGUID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodUUID = /* @__PURE__ */ $constructor("ZodUUID", (inst, def) => {
  $ZodUUID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodURL = /* @__PURE__ */ $constructor("ZodURL", (inst, def) => {
  $ZodURL.init(inst, def);
  ZodStringFormat.init(inst, def);
});
function url(params) {
  return _url(ZodURL, params);
}
var ZodEmoji = /* @__PURE__ */ $constructor("ZodEmoji", (inst, def) => {
  $ZodEmoji.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodNanoID = /* @__PURE__ */ $constructor("ZodNanoID", (inst, def) => {
  $ZodNanoID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodCUID = /* @__PURE__ */ $constructor("ZodCUID", (inst, def) => {
  $ZodCUID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodCUID2 = /* @__PURE__ */ $constructor("ZodCUID2", (inst, def) => {
  $ZodCUID2.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodULID = /* @__PURE__ */ $constructor("ZodULID", (inst, def) => {
  $ZodULID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodXID = /* @__PURE__ */ $constructor("ZodXID", (inst, def) => {
  $ZodXID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodKSUID = /* @__PURE__ */ $constructor("ZodKSUID", (inst, def) => {
  $ZodKSUID.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodIPv4 = /* @__PURE__ */ $constructor("ZodIPv4", (inst, def) => {
  $ZodIPv4.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodIPv6 = /* @__PURE__ */ $constructor("ZodIPv6", (inst, def) => {
  $ZodIPv6.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodCIDRv4 = /* @__PURE__ */ $constructor("ZodCIDRv4", (inst, def) => {
  $ZodCIDRv4.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodCIDRv6 = /* @__PURE__ */ $constructor("ZodCIDRv6", (inst, def) => {
  $ZodCIDRv6.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodBase64 = /* @__PURE__ */ $constructor("ZodBase64", (inst, def) => {
  $ZodBase64.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodBase64URL = /* @__PURE__ */ $constructor("ZodBase64URL", (inst, def) => {
  $ZodBase64URL.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodE164 = /* @__PURE__ */ $constructor("ZodE164", (inst, def) => {
  $ZodE164.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodJWT = /* @__PURE__ */ $constructor("ZodJWT", (inst, def) => {
  $ZodJWT.init(inst, def);
  ZodStringFormat.init(inst, def);
});
var ZodNumber = /* @__PURE__ */ $constructor("ZodNumber", (inst, def) => {
  $ZodNumber.init(inst, def);
  ZodType.init(inst, def);
  inst.gt = (value, params) => inst.check(_gt(value, params));
  inst.gte = (value, params) => inst.check(_gte(value, params));
  inst.min = (value, params) => inst.check(_gte(value, params));
  inst.lt = (value, params) => inst.check(_lt(value, params));
  inst.lte = (value, params) => inst.check(_lte(value, params));
  inst.max = (value, params) => inst.check(_lte(value, params));
  inst.int = (params) => inst.check(int(params));
  inst.safe = (params) => inst.check(int(params));
  inst.positive = (params) => inst.check(_gt(0, params));
  inst.nonnegative = (params) => inst.check(_gte(0, params));
  inst.negative = (params) => inst.check(_lt(0, params));
  inst.nonpositive = (params) => inst.check(_lte(0, params));
  inst.multipleOf = (value, params) => inst.check(_multipleOf(value, params));
  inst.step = (value, params) => inst.check(_multipleOf(value, params));
  inst.finite = () => inst;
  const bag = inst._zod.bag;
  inst.minValue = Math.max(bag.minimum ?? Number.NEGATIVE_INFINITY, bag.exclusiveMinimum ?? Number.NEGATIVE_INFINITY) ?? null;
  inst.maxValue = Math.min(bag.maximum ?? Number.POSITIVE_INFINITY, bag.exclusiveMaximum ?? Number.POSITIVE_INFINITY) ?? null;
  inst.isInt = (bag.format ?? "").includes("int") || Number.isSafeInteger(bag.multipleOf ?? 0.5);
  inst.isFinite = true;
  inst.format = bag.format ?? null;
});
function number2(params) {
  return _number(ZodNumber, params);
}
var ZodNumberFormat = /* @__PURE__ */ $constructor("ZodNumberFormat", (inst, def) => {
  $ZodNumberFormat.init(inst, def);
  ZodNumber.init(inst, def);
});
function int(params) {
  return _int(ZodNumberFormat, params);
}
var ZodBoolean = /* @__PURE__ */ $constructor("ZodBoolean", (inst, def) => {
  $ZodBoolean.init(inst, def);
  ZodType.init(inst, def);
});
function boolean2(params) {
  return _boolean(ZodBoolean, params);
}
var ZodUnknown = /* @__PURE__ */ $constructor("ZodUnknown", (inst, def) => {
  $ZodUnknown.init(inst, def);
  ZodType.init(inst, def);
});
function unknown() {
  return _unknown(ZodUnknown);
}
var ZodNever = /* @__PURE__ */ $constructor("ZodNever", (inst, def) => {
  $ZodNever.init(inst, def);
  ZodType.init(inst, def);
});
function never(params) {
  return _never(ZodNever, params);
}
var ZodArray = /* @__PURE__ */ $constructor("ZodArray", (inst, def) => {
  $ZodArray.init(inst, def);
  ZodType.init(inst, def);
  inst.element = def.element;
  inst.min = (minLength, params) => inst.check(_minLength(minLength, params));
  inst.nonempty = (params) => inst.check(_minLength(1, params));
  inst.max = (maxLength, params) => inst.check(_maxLength(maxLength, params));
  inst.length = (len, params) => inst.check(_length(len, params));
  inst.unwrap = () => inst.element;
});
function array(element, params) {
  return _array(ZodArray, element, params);
}
var ZodObject = /* @__PURE__ */ $constructor("ZodObject", (inst, def) => {
  $ZodObject.init(inst, def);
  ZodType.init(inst, def);
  defineLazy(inst, "shape", () => def.shape);
  inst.keyof = () => _enum(Object.keys(inst._zod.def.shape));
  inst.catchall = (catchall) => inst.clone({ ...inst._zod.def, catchall });
  inst.passthrough = () => inst.clone({ ...inst._zod.def, catchall: unknown() });
  inst.loose = () => inst.clone({ ...inst._zod.def, catchall: unknown() });
  inst.strict = () => inst.clone({ ...inst._zod.def, catchall: never() });
  inst.strip = () => inst.clone({ ...inst._zod.def, catchall: undefined });
  inst.extend = (incoming) => {
    return extend(inst, incoming);
  };
  inst.merge = (other) => merge(inst, other);
  inst.pick = (mask) => pick(inst, mask);
  inst.omit = (mask) => omit(inst, mask);
  inst.partial = (...args) => partial(ZodOptional, inst, args[0]);
  inst.required = (...args) => required(ZodNonOptional, inst, args[0]);
});
function object(shape, params) {
  const def = {
    type: "object",
    get shape() {
      assignProp(this, "shape", { ...shape });
      return this.shape;
    },
    ...normalizeParams(params)
  };
  return new ZodObject(def);
}
var ZodUnion = /* @__PURE__ */ $constructor("ZodUnion", (inst, def) => {
  $ZodUnion.init(inst, def);
  ZodType.init(inst, def);
  inst.options = def.options;
});
function union(options, params) {
  return new ZodUnion({
    type: "union",
    options,
    ...normalizeParams(params)
  });
}
var ZodIntersection = /* @__PURE__ */ $constructor("ZodIntersection", (inst, def) => {
  $ZodIntersection.init(inst, def);
  ZodType.init(inst, def);
});
function intersection(left, right) {
  return new ZodIntersection({
    type: "intersection",
    left,
    right
  });
}
var ZodRecord = /* @__PURE__ */ $constructor("ZodRecord", (inst, def) => {
  $ZodRecord.init(inst, def);
  ZodType.init(inst, def);
  inst.keyType = def.keyType;
  inst.valueType = def.valueType;
});
function record(keyType, valueType, params) {
  return new ZodRecord({
    type: "record",
    keyType,
    valueType,
    ...normalizeParams(params)
  });
}
var ZodEnum = /* @__PURE__ */ $constructor("ZodEnum", (inst, def) => {
  $ZodEnum.init(inst, def);
  ZodType.init(inst, def);
  inst.enum = def.entries;
  inst.options = Object.values(def.entries);
  const keys = new Set(Object.keys(def.entries));
  inst.extract = (values, params) => {
    const newEntries = {};
    for (const value of values) {
      if (keys.has(value)) {
        newEntries[value] = def.entries[value];
      } else
        throw new Error(`Key ${value} not found in enum`);
    }
    return new ZodEnum({
      ...def,
      checks: [],
      ...normalizeParams(params),
      entries: newEntries
    });
  };
  inst.exclude = (values, params) => {
    const newEntries = { ...def.entries };
    for (const value of values) {
      if (keys.has(value)) {
        delete newEntries[value];
      } else
        throw new Error(`Key ${value} not found in enum`);
    }
    return new ZodEnum({
      ...def,
      checks: [],
      ...normalizeParams(params),
      entries: newEntries
    });
  };
});
function _enum(values, params) {
  const entries = Array.isArray(values) ? Object.fromEntries(values.map((v) => [v, v])) : values;
  return new ZodEnum({
    type: "enum",
    entries,
    ...normalizeParams(params)
  });
}
var ZodLiteral = /* @__PURE__ */ $constructor("ZodLiteral", (inst, def) => {
  $ZodLiteral.init(inst, def);
  ZodType.init(inst, def);
  inst.values = new Set(def.values);
  Object.defineProperty(inst, "value", {
    get() {
      if (def.values.length > 1) {
        throw new Error("This schema contains multiple valid literal values. Use `.values` instead.");
      }
      return def.values[0];
    }
  });
});
function literal(value, params) {
  return new ZodLiteral({
    type: "literal",
    values: Array.isArray(value) ? value : [value],
    ...normalizeParams(params)
  });
}
var ZodTransform = /* @__PURE__ */ $constructor("ZodTransform", (inst, def) => {
  $ZodTransform.init(inst, def);
  ZodType.init(inst, def);
  inst._zod.parse = (payload, _ctx) => {
    payload.addIssue = (issue2) => {
      if (typeof issue2 === "string") {
        payload.issues.push(issue(issue2, payload.value, def));
      } else {
        const _issue = issue2;
        if (_issue.fatal)
          _issue.continue = false;
        _issue.code ?? (_issue.code = "custom");
        _issue.input ?? (_issue.input = payload.value);
        _issue.inst ?? (_issue.inst = inst);
        _issue.continue ?? (_issue.continue = true);
        payload.issues.push(issue(_issue));
      }
    };
    const output = def.transform(payload.value, payload);
    if (output instanceof Promise) {
      return output.then((output) => {
        payload.value = output;
        return payload;
      });
    }
    payload.value = output;
    return payload;
  };
});
function transform(fn) {
  return new ZodTransform({
    type: "transform",
    transform: fn
  });
}
var ZodOptional = /* @__PURE__ */ $constructor("ZodOptional", (inst, def) => {
  $ZodOptional.init(inst, def);
  ZodType.init(inst, def);
  inst.unwrap = () => inst._zod.def.innerType;
});
function optional(innerType) {
  return new ZodOptional({
    type: "optional",
    innerType
  });
}
var ZodNullable = /* @__PURE__ */ $constructor("ZodNullable", (inst, def) => {
  $ZodNullable.init(inst, def);
  ZodType.init(inst, def);
  inst.unwrap = () => inst._zod.def.innerType;
});
function nullable(innerType) {
  return new ZodNullable({
    type: "nullable",
    innerType
  });
}
var ZodDefault = /* @__PURE__ */ $constructor("ZodDefault", (inst, def) => {
  $ZodDefault.init(inst, def);
  ZodType.init(inst, def);
  inst.unwrap = () => inst._zod.def.innerType;
  inst.removeDefault = inst.unwrap;
});
function _default(innerType, defaultValue) {
  return new ZodDefault({
    type: "default",
    innerType,
    get defaultValue() {
      return typeof defaultValue === "function" ? defaultValue() : defaultValue;
    }
  });
}
var ZodPrefault = /* @__PURE__ */ $constructor("ZodPrefault", (inst, def) => {
  $ZodPrefault.init(inst, def);
  ZodType.init(inst, def);
  inst.unwrap = () => inst._zod.def.innerType;
});
function prefault(innerType, defaultValue) {
  return new ZodPrefault({
    type: "prefault",
    innerType,
    get defaultValue() {
      return typeof defaultValue === "function" ? defaultValue() : defaultValue;
    }
  });
}
var ZodNonOptional = /* @__PURE__ */ $constructor("ZodNonOptional", (inst, def) => {
  $ZodNonOptional.init(inst, def);
  ZodType.init(inst, def);
  inst.unwrap = () => inst._zod.def.innerType;
});
function nonoptional(innerType, params) {
  return new ZodNonOptional({
    type: "nonoptional",
    innerType,
    ...normalizeParams(params)
  });
}
var ZodCatch = /* @__PURE__ */ $constructor("ZodCatch", (inst, def) => {
  $ZodCatch.init(inst, def);
  ZodType.init(inst, def);
  inst.unwrap = () => inst._zod.def.innerType;
  inst.removeCatch = inst.unwrap;
});
function _catch(innerType, catchValue) {
  return new ZodCatch({
    type: "catch",
    innerType,
    catchValue: typeof catchValue === "function" ? catchValue : () => catchValue
  });
}
var ZodPipe = /* @__PURE__ */ $constructor("ZodPipe", (inst, def) => {
  $ZodPipe.init(inst, def);
  ZodType.init(inst, def);
  inst.in = def.in;
  inst.out = def.out;
});
function pipe(in_, out) {
  return new ZodPipe({
    type: "pipe",
    in: in_,
    out
  });
}
var ZodReadonly = /* @__PURE__ */ $constructor("ZodReadonly", (inst, def) => {
  $ZodReadonly.init(inst, def);
  ZodType.init(inst, def);
});
function readonly(innerType) {
  return new ZodReadonly({
    type: "readonly",
    innerType
  });
}
var ZodCustom = /* @__PURE__ */ $constructor("ZodCustom", (inst, def) => {
  $ZodCustom.init(inst, def);
  ZodType.init(inst, def);
});
function check(fn) {
  const ch = new $ZodCheck({
    check: "custom"
  });
  ch._zod.check = fn;
  return ch;
}
function refine(fn, _params = {}) {
  return _refine(ZodCustom, fn, _params);
}
function superRefine(fn) {
  const ch = check((payload) => {
    payload.addIssue = (issue2) => {
      if (typeof issue2 === "string") {
        payload.issues.push(issue(issue2, payload.value, ch._zod.def));
      } else {
        const _issue = issue2;
        if (_issue.fatal)
          _issue.continue = false;
        _issue.code ?? (_issue.code = "custom");
        _issue.input ?? (_issue.input = payload.value);
        _issue.inst ?? (_issue.inst = ch);
        _issue.continue ?? (_issue.continue = !ch._zod.def.abort);
        payload.issues.push(issue(_issue));
      }
    };
    return fn(payload.value, payload);
  });
  return ch;
}
// node_modules/zod/v4/classic/external.js
config(en_default());
// node_modules/@agentclientprotocol/sdk/dist/schema/index.js
var AGENT_METHODS = {
  initialize: "initialize",
  authenticate: "authenticate",
  providers_list: "providers/list",
  providers_set: "providers/set",
  providers_disable: "providers/disable",
  session_new: "session/new",
  session_load: "session/load",
  session_set_mode: "session/set_mode",
  session_set_config_option: "session/set_config_option",
  session_prompt: "session/prompt",
  session_cancel: "session/cancel",
  mcp_message: "mcp/message",
  session_list: "session/list",
  session_delete: "session/delete",
  session_fork: "session/fork",
  session_resume: "session/resume",
  session_close: "session/close",
  logout: "logout",
  nes_start: "nes/start",
  nes_suggest: "nes/suggest",
  nes_accept: "nes/accept",
  nes_reject: "nes/reject",
  nes_close: "nes/close",
  document_did_open: "document/didOpen",
  document_did_change: "document/didChange",
  document_did_close: "document/didClose",
  document_did_save: "document/didSave",
  document_did_focus: "document/didFocus"
};
var CLIENT_METHODS = {
  session_request_permission: "session/request_permission",
  session_update: "session/update",
  fs_write_text_file: "fs/write_text_file",
  fs_read_text_file: "fs/read_text_file",
  terminal_create: "terminal/create",
  terminal_output: "terminal/output",
  terminal_release: "terminal/release",
  terminal_wait_for_exit: "terminal/wait_for_exit",
  terminal_kill: "terminal/kill",
  mcp_connect: "mcp/connect",
  mcp_message: "mcp/message",
  mcp_disconnect: "mcp/disconnect",
  elicitation_create: "elicitation/create",
  elicitation_complete: "elicitation/complete"
};

// node_modules/@agentclientprotocol/sdk/dist/schema-deserialize.js
var skippedItem = Symbol("skippedItem");
function defaultOnError(schema, fallback) {
  return schema.catch(fallback);
}
function requiredDefaultOnError(schema, fallback) {
  const schemaWithCatch = schema.catch(fallback);
  return unknown().transform((value, context) => {
    if (value !== undefined)
      return schemaWithCatch.parse(value);
    context.addIssue({
      code: "custom",
      message: "Required value is missing"
    });
    return NEVER;
  });
}
function vecSkipError(itemSchema) {
  return array(itemSchema.catch(skippedItem)).transform((items) => items.filter((item) => item !== skippedItem));
}

// node_modules/@agentclientprotocol/sdk/dist/schema/zod.gen.js
var zRequestId = union([number2(), string2()]).nullable();
var zSessionId = string2();
var zWriteTextFileRequest = object({
  sessionId: zSessionId,
  path: string2(),
  content: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zReadTextFileRequest = object({
  sessionId: zSessionId,
  path: string2(),
  line: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  limit: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zToolCallId = string2();
var zToolKind = union([
  literal("read"),
  literal("edit"),
  literal("delete"),
  literal("move"),
  literal("search"),
  literal("execute"),
  literal("think"),
  literal("fetch"),
  literal("switch_mode"),
  literal("other")
]);
var zToolCallStatus = union([
  literal("pending"),
  literal("in_progress"),
  literal("completed"),
  literal("failed")
]);
var zRole = _enum(["assistant", "user"]);
var zAnnotations = object({
  audience: defaultOnError(vecSkipError(zRole).nullish(), () => {
    return;
  }),
  lastModified: string2().nullish(),
  priority: number2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zTextContent = object({
  annotations: defaultOnError(zAnnotations.nullish(), () => {
    return;
  }),
  text: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zImageContent = object({
  annotations: defaultOnError(zAnnotations.nullish(), () => {
    return;
  }),
  data: string2(),
  mimeType: string2(),
  uri: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zAudioContent = object({
  annotations: defaultOnError(zAnnotations.nullish(), () => {
    return;
  }),
  data: string2(),
  mimeType: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zResourceLink = object({
  annotations: defaultOnError(zAnnotations.nullish(), () => {
    return;
  }),
  description: string2().nullish(),
  mimeType: string2().nullish(),
  name: string2(),
  size: number2().nullish(),
  title: string2().nullish(),
  uri: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zTextResourceContents = object({
  mimeType: string2().nullish(),
  text: string2(),
  uri: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zBlobResourceContents = object({
  blob: string2(),
  mimeType: string2().nullish(),
  uri: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zEmbeddedResourceResource = union([
  zTextResourceContents,
  zBlobResourceContents
]);
var zEmbeddedResource = object({
  annotations: defaultOnError(zAnnotations.nullish(), () => {
    return;
  }),
  resource: zEmbeddedResourceResource,
  _meta: record(string2(), unknown()).nullish()
});
var zContentBlock = union([
  zTextContent.and(object({
    type: literal("text")
  })),
  zImageContent.and(object({
    type: literal("image")
  })),
  zAudioContent.and(object({
    type: literal("audio")
  })),
  zResourceLink.and(object({
    type: literal("resource_link")
  })),
  zEmbeddedResource.and(object({
    type: literal("resource")
  }))
]);
var zContent = object({
  content: zContentBlock,
  _meta: record(string2(), unknown()).nullish()
});
var zDiff = object({
  path: string2(),
  oldText: string2().nullish(),
  newText: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zTerminal = object({
  terminalId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zToolCallContent = union([
  zContent.and(object({
    type: literal("content")
  })),
  zDiff.and(object({
    type: literal("diff")
  })),
  zTerminal.and(object({
    type: literal("terminal")
  }))
]);
var zToolCallLocation = object({
  path: string2(),
  line: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zToolCallUpdate = object({
  toolCallId: zToolCallId,
  kind: defaultOnError(zToolKind.nullish(), () => {
    return;
  }),
  status: defaultOnError(zToolCallStatus.nullish(), () => {
    return;
  }),
  title: string2().nullish(),
  content: defaultOnError(vecSkipError(zToolCallContent).nullish(), () => {
    return;
  }),
  locations: defaultOnError(vecSkipError(zToolCallLocation).nullish(), () => {
    return;
  }),
  rawInput: unknown().optional(),
  rawOutput: unknown().optional(),
  _meta: record(string2(), unknown()).nullish()
});
var zPermissionOptionId = string2();
var zPermissionOptionKind = union([
  literal("allow_once"),
  literal("allow_always"),
  literal("reject_once"),
  literal("reject_always")
]);
var zPermissionOption = object({
  optionId: zPermissionOptionId,
  name: string2(),
  kind: zPermissionOptionKind,
  _meta: record(string2(), unknown()).nullish()
});
var zRequestPermissionRequest = object({
  sessionId: zSessionId,
  toolCall: zToolCallUpdate,
  options: array(zPermissionOption),
  _meta: record(string2(), unknown()).nullish()
});
var zEnvVariable = object({
  name: string2(),
  value: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zCreateTerminalRequest = object({
  sessionId: zSessionId,
  command: string2(),
  args: array(string2()).optional(),
  env: array(zEnvVariable).optional(),
  cwd: string2().nullish(),
  outputByteLimit: number2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zTerminalOutputRequest = object({
  sessionId: zSessionId,
  terminalId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zReleaseTerminalRequest = object({
  sessionId: zSessionId,
  terminalId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zWaitForTerminalExitRequest = object({
  sessionId: zSessionId,
  terminalId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zKillTerminalRequest = object({
  sessionId: zSessionId,
  terminalId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationSessionScope = object({
  sessionId: zSessionId,
  toolCallId: zToolCallId.nullish()
});
var zElicitationRequestScope = object({
  requestId: zRequestId
});
var zElicitationSchemaType = literal("object");
var zStringFormat = union([
  literal("email"),
  literal("uri"),
  literal("date"),
  literal("date-time")
]);
var zEnumOption = object({
  const: string2(),
  title: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zStringPropertySchema = object({
  title: string2().nullish(),
  description: string2().nullish(),
  minLength: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  maxLength: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  pattern: string2().nullish(),
  format: zStringFormat.nullish(),
  default: string2().nullish(),
  enum: array(string2()).nullish(),
  oneOf: array(zEnumOption).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zNumberPropertySchema = object({
  title: string2().nullish(),
  description: string2().nullish(),
  minimum: number2().nullish(),
  maximum: number2().nullish(),
  default: number2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zIntegerPropertySchema = object({
  title: string2().nullish(),
  description: string2().nullish(),
  minimum: number2().nullish(),
  maximum: number2().nullish(),
  default: number2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zBooleanPropertySchema = object({
  title: string2().nullish(),
  description: string2().nullish(),
  default: boolean2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationStringType = literal("string");
var zUntitledMultiSelectItems = object({
  type: zElicitationStringType,
  enum: array(string2()),
  _meta: record(string2(), unknown()).nullish()
});
var zTitledMultiSelectItems = object({
  anyOf: array(zEnumOption),
  _meta: record(string2(), unknown()).nullish()
});
var zMultiSelectItems = union([
  zUntitledMultiSelectItems,
  zTitledMultiSelectItems
]);
var zMultiSelectPropertySchema = object({
  title: string2().nullish(),
  description: string2().nullish(),
  minItems: number2().nullish(),
  maxItems: number2().nullish(),
  items: zMultiSelectItems,
  default: array(string2()).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationPropertySchema = union([
  zStringPropertySchema.and(object({
    type: literal("string")
  })),
  zNumberPropertySchema.and(object({
    type: literal("number")
  })),
  zIntegerPropertySchema.and(object({
    type: literal("integer")
  })),
  zBooleanPropertySchema.and(object({
    type: literal("boolean")
  })),
  zMultiSelectPropertySchema.and(object({
    type: literal("array")
  }))
]);
var zElicitationSchema = object({
  type: zElicitationSchemaType.optional().default("object"),
  title: string2().nullish(),
  properties: record(string2(), zElicitationPropertySchema).optional().default({}),
  required: array(string2()).nullish(),
  description: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationFormMode = intersection(union([zElicitationSessionScope, zElicitationRequestScope]), object({
  requestedSchema: zElicitationSchema
}));
var zElicitationId = string2();
var zElicitationUrlMode = intersection(union([zElicitationSessionScope, zElicitationRequestScope]), object({
  elicitationId: zElicitationId,
  url: url()
}));
var zCreateElicitationRequest = intersection(union([
  zElicitationFormMode.and(object({
    mode: literal("form")
  })),
  zElicitationUrlMode.and(object({
    mode: literal("url")
  }))
]), object({
  message: string2(),
  _meta: record(string2(), unknown()).nullish()
}));
var zMcpServerAcpId = string2();
var zConnectMcpRequest = object({
  acpId: zMcpServerAcpId,
  _meta: record(string2(), unknown()).nullish()
});
var zMcpConnectionId = string2();
var zMessageMcpRequest = object({
  connectionId: zMcpConnectionId,
  method: string2(),
  params: record(string2(), unknown()).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zDisconnectMcpRequest = object({
  connectionId: zMcpConnectionId,
  _meta: record(string2(), unknown()).nullish()
});
var zExtRequest = unknown();
var zAgentRequest = object({
  id: zRequestId,
  method: string2(),
  params: union([
    zWriteTextFileRequest,
    zReadTextFileRequest,
    zRequestPermissionRequest,
    zCreateTerminalRequest,
    zTerminalOutputRequest,
    zReleaseTerminalRequest,
    zWaitForTerminalExitRequest,
    zKillTerminalRequest,
    zCreateElicitationRequest,
    zConnectMcpRequest,
    zMessageMcpRequest,
    zDisconnectMcpRequest,
    zExtRequest
  ]).nullish()
});
var zProtocolVersion = int().gte(0).lte(65535);
var zPromptCapabilities = object({
  image: boolean2().optional().default(false),
  audio: boolean2().optional().default(false),
  embeddedContext: boolean2().optional().default(false),
  _meta: record(string2(), unknown()).nullish()
});
var zMcpCapabilities = object({
  http: boolean2().optional().default(false),
  sse: boolean2().optional().default(false),
  acp: boolean2().optional().default(false),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionListCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionDeleteCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionAdditionalDirectoriesCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionForkCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionResumeCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionCloseCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionCapabilities = object({
  list: defaultOnError(zSessionListCapabilities.nullish(), () => {
    return;
  }),
  delete: defaultOnError(zSessionDeleteCapabilities.nullish(), () => {
    return;
  }),
  additionalDirectories: defaultOnError(zSessionAdditionalDirectoriesCapabilities.nullish(), () => {
    return;
  }),
  fork: defaultOnError(zSessionForkCapabilities.nullish(), () => {
    return;
  }),
  resume: defaultOnError(zSessionResumeCapabilities.nullish(), () => {
    return;
  }),
  close: defaultOnError(zSessionCloseCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zLogoutCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zAgentAuthCapabilities = object({
  logout: defaultOnError(zLogoutCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zProvidersCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesDocumentDidOpenCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zTextDocumentSyncKind = union([
  literal("full"),
  literal("incremental")
]);
var zNesDocumentDidChangeCapabilities = object({
  syncKind: zTextDocumentSyncKind,
  _meta: record(string2(), unknown()).nullish()
});
var zNesDocumentDidCloseCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesDocumentDidSaveCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesDocumentDidFocusCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesDocumentEventCapabilities = object({
  didOpen: defaultOnError(zNesDocumentDidOpenCapabilities.nullish(), () => {
    return;
  }),
  didChange: defaultOnError(zNesDocumentDidChangeCapabilities.nullish(), () => {
    return;
  }),
  didClose: defaultOnError(zNesDocumentDidCloseCapabilities.nullish(), () => {
    return;
  }),
  didSave: defaultOnError(zNesDocumentDidSaveCapabilities.nullish(), () => {
    return;
  }),
  didFocus: defaultOnError(zNesDocumentDidFocusCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesEventCapabilities = object({
  document: defaultOnError(zNesDocumentEventCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesRecentFilesCapabilities = object({
  maxCount: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesRelatedSnippetsCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesEditHistoryCapabilities = object({
  maxCount: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesUserActionsCapabilities = object({
  maxCount: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesOpenFilesCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesDiagnosticsCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesContextCapabilities = object({
  recentFiles: defaultOnError(zNesRecentFilesCapabilities.nullish(), () => {
    return;
  }),
  relatedSnippets: defaultOnError(zNesRelatedSnippetsCapabilities.nullish(), () => {
    return;
  }),
  editHistory: defaultOnError(zNesEditHistoryCapabilities.nullish(), () => {
    return;
  }),
  userActions: defaultOnError(zNesUserActionsCapabilities.nullish(), () => {
    return;
  }),
  openFiles: defaultOnError(zNesOpenFilesCapabilities.nullish(), () => {
    return;
  }),
  diagnostics: defaultOnError(zNesDiagnosticsCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesCapabilities = object({
  events: defaultOnError(zNesEventCapabilities.nullish(), () => {
    return;
  }),
  context: defaultOnError(zNesContextCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zPositionEncodingKind = union([
  literal("utf-16"),
  literal("utf-32"),
  literal("utf-8")
]);
var zAgentCapabilities = object({
  loadSession: boolean2().optional().default(false),
  promptCapabilities: zPromptCapabilities.optional().default({
    image: false,
    audio: false,
    embeddedContext: false
  }),
  mcpCapabilities: zMcpCapabilities.optional().default({
    http: false,
    sse: false,
    acp: false
  }),
  sessionCapabilities: zSessionCapabilities.optional().default({}),
  auth: zAgentAuthCapabilities.optional().default({}),
  providers: defaultOnError(zProvidersCapabilities.nullish(), () => {
    return;
  }),
  nes: defaultOnError(zNesCapabilities.nullish(), () => {
    return;
  }),
  positionEncoding: defaultOnError(zPositionEncodingKind.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthEnvVar = object({
  name: string2(),
  label: string2().nullish(),
  secret: boolean2().optional().default(true),
  optional: boolean2().optional().default(false),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthMethodEnvVar = object({
  id: string2(),
  name: string2(),
  description: string2().nullish(),
  vars: array(zAuthEnvVar),
  link: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthMethodTerminal = object({
  id: string2(),
  name: string2(),
  description: string2().nullish(),
  args: array(string2()).optional(),
  env: record(string2(), string2()).optional(),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthMethodAgent = object({
  id: string2(),
  name: string2(),
  description: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthMethod = union([
  zAuthMethodEnvVar.and(object({
    type: literal("env_var")
  })),
  zAuthMethodTerminal.and(object({
    type: literal("terminal")
  })),
  zAuthMethodAgent
]);
var zImplementation = object({
  name: string2(),
  title: string2().nullish(),
  version: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zInitializeResponse = object({
  protocolVersion: zProtocolVersion,
  agentCapabilities: zAgentCapabilities.optional().default({
    loadSession: false,
    promptCapabilities: {
      image: false,
      audio: false,
      embeddedContext: false
    },
    mcpCapabilities: {
      http: false,
      sse: false,
      acp: false
    },
    sessionCapabilities: {},
    auth: {}
  }),
  authMethods: defaultOnError(vecSkipError(zAuthMethod).optional().default([]), () => []),
  agentInfo: defaultOnError(zImplementation.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthenticateResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zLlmProtocol = union([
  literal("anthropic"),
  literal("openai"),
  literal("azure"),
  literal("vertex"),
  literal("bedrock"),
  string2()
]);
var zProviderCurrentConfig = object({
  apiType: zLlmProtocol,
  baseUrl: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zProviderInfo = object({
  id: string2(),
  supported: requiredDefaultOnError(vecSkipError(zLlmProtocol), () => []),
  required: boolean2(),
  current: zProviderCurrentConfig.nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zListProvidersResponse = object({
  providers: requiredDefaultOnError(vecSkipError(zProviderInfo), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zSetProviderResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zDisableProviderResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zLogoutResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSessionModeId = string2();
var zSessionMode = object({
  id: zSessionModeId,
  name: string2(),
  description: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionModeState = object({
  currentModeId: zSessionModeId,
  availableModes: requiredDefaultOnError(vecSkipError(zSessionMode), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionConfigId = string2();
var zSessionConfigOptionCategory = union([
  literal("mode"),
  literal("model"),
  literal("thought_level"),
  string2()
]);
var zSessionConfigValueId = string2();
var zSessionConfigSelectOption = object({
  value: zSessionConfigValueId,
  name: string2(),
  description: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionConfigGroupId = string2();
var zSessionConfigSelectGroup = object({
  group: zSessionConfigGroupId,
  name: string2(),
  options: array(zSessionConfigSelectOption),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionConfigSelectOptions = union([
  array(zSessionConfigSelectOption),
  array(zSessionConfigSelectGroup)
]);
var zSessionConfigSelect = object({
  currentValue: zSessionConfigValueId,
  options: zSessionConfigSelectOptions
});
var zSessionConfigBoolean = object({
  currentValue: boolean2()
});
var zSessionConfigOption = intersection(union([
  zSessionConfigSelect.and(object({
    type: literal("select")
  })),
  zSessionConfigBoolean.and(object({
    type: literal("boolean")
  }))
]), object({
  id: zSessionConfigId,
  name: string2(),
  description: string2().nullish(),
  category: defaultOnError(zSessionConfigOptionCategory.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
}));
var zNewSessionResponse = object({
  sessionId: zSessionId,
  modes: defaultOnError(zSessionModeState.nullish(), () => {
    return;
  }),
  configOptions: defaultOnError(vecSkipError(zSessionConfigOption).nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zLoadSessionResponse = object({
  modes: defaultOnError(zSessionModeState.nullish(), () => {
    return;
  }),
  configOptions: defaultOnError(vecSkipError(zSessionConfigOption).nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionInfo = object({
  sessionId: zSessionId,
  cwd: string2(),
  additionalDirectories: array(string2()).optional(),
  title: defaultOnError(string2().nullish(), () => {
    return;
  }),
  updatedAt: defaultOnError(string2().nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zListSessionsResponse = object({
  sessions: requiredDefaultOnError(vecSkipError(zSessionInfo), () => []),
  nextCursor: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zDeleteSessionResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zForkSessionResponse = object({
  sessionId: zSessionId,
  modes: defaultOnError(zSessionModeState.nullish(), () => {
    return;
  }),
  configOptions: defaultOnError(vecSkipError(zSessionConfigOption).nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zResumeSessionResponse = object({
  modes: defaultOnError(zSessionModeState.nullish(), () => {
    return;
  }),
  configOptions: defaultOnError(vecSkipError(zSessionConfigOption).nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zCloseSessionResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSetSessionModeResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSetSessionConfigOptionResponse = object({
  configOptions: requiredDefaultOnError(vecSkipError(zSessionConfigOption), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zStopReason = union([
  literal("end_turn"),
  literal("max_tokens"),
  literal("max_turn_requests"),
  literal("refusal"),
  literal("cancelled")
]);
var zUsage = object({
  totalTokens: number2(),
  inputTokens: number2(),
  outputTokens: number2(),
  thoughtTokens: number2().nullish(),
  cachedReadTokens: number2().nullish(),
  cachedWriteTokens: number2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zPromptResponse = object({
  stopReason: zStopReason,
  usage: defaultOnError(zUsage.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zStartNesResponse = object({
  sessionId: zSessionId,
  _meta: record(string2(), unknown()).nullish()
});
var zPosition = object({
  line: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }),
  character: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zRange = object({
  start: zPosition,
  end: zPosition,
  _meta: record(string2(), unknown()).nullish()
});
var zNesTextEdit = object({
  range: zRange,
  newText: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesEditSuggestion = object({
  id: string2(),
  uri: string2(),
  edits: array(zNesTextEdit),
  cursorPosition: defaultOnError(zPosition.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesJumpSuggestion = object({
  id: string2(),
  uri: string2(),
  position: zPosition,
  _meta: record(string2(), unknown()).nullish()
});
var zNesRenameSuggestion = object({
  id: string2(),
  uri: string2(),
  position: zPosition,
  newName: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesSearchAndReplaceSuggestion = object({
  id: string2(),
  uri: string2(),
  search: string2(),
  replace: string2(),
  isRegex: boolean2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesSuggestion = union([
  zNesEditSuggestion.and(object({
    kind: literal("edit")
  })),
  zNesJumpSuggestion.and(object({
    kind: literal("jump")
  })),
  zNesRenameSuggestion.and(object({
    kind: literal("rename")
  })),
  zNesSearchAndReplaceSuggestion.and(object({
    kind: literal("searchAndReplace")
  }))
]);
var zSuggestNesResponse = object({
  suggestions: requiredDefaultOnError(vecSkipError(zNesSuggestion), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zCloseNesResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zExtResponse = unknown();
var zMessageMcpResponse = unknown();
var zErrorCode = union([
  literal(-32700),
  literal(-32600),
  literal(-32601),
  literal(-32602),
  literal(-32603),
  literal(-32800),
  literal(-32000),
  literal(-32002),
  literal(-32042),
  int().min(-2147483648, {
    error: "Invalid value: Expected int32 to be >= -2147483648"
  }).max(2147483647, {
    error: "Invalid value: Expected int32 to be <= 2147483647"
  })
]);
var zError = object({
  code: zErrorCode,
  message: string2(),
  data: unknown().optional()
});
var zAgentResponse = union([
  object({
    id: zRequestId,
    result: union([
      zInitializeResponse,
      zAuthenticateResponse,
      zListProvidersResponse,
      zSetProviderResponse,
      zDisableProviderResponse,
      zLogoutResponse,
      zNewSessionResponse,
      zLoadSessionResponse,
      zListSessionsResponse,
      zDeleteSessionResponse,
      zForkSessionResponse,
      zResumeSessionResponse,
      zCloseSessionResponse,
      zSetSessionModeResponse,
      zSetSessionConfigOptionResponse,
      zPromptResponse,
      zStartNesResponse,
      zSuggestNesResponse,
      zCloseNesResponse,
      zExtResponse,
      zMessageMcpResponse
    ])
  }),
  object({
    id: zRequestId,
    error: zError
  })
]);
var zMessageId = string2();
var zContentChunk = object({
  content: zContentBlock,
  messageId: zMessageId.nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zToolCall = object({
  toolCallId: zToolCallId,
  title: string2(),
  kind: zToolKind.optional(),
  status: zToolCallStatus.optional(),
  content: defaultOnError(vecSkipError(zToolCallContent).optional(), () => []),
  locations: defaultOnError(vecSkipError(zToolCallLocation).optional(), () => []),
  rawInput: unknown().optional(),
  rawOutput: unknown().optional(),
  _meta: record(string2(), unknown()).nullish()
});
var zPlanEntryPriority = union([
  literal("high"),
  literal("medium"),
  literal("low")
]);
var zPlanEntryStatus = union([
  literal("pending"),
  literal("in_progress"),
  literal("completed")
]);
var zPlanEntry = object({
  content: string2(),
  priority: zPlanEntryPriority,
  status: zPlanEntryStatus,
  _meta: record(string2(), unknown()).nullish()
});
var zPlan = object({
  entries: requiredDefaultOnError(vecSkipError(zPlanEntry), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zPlanId = string2();
var zPlanItems = object({
  id: zPlanId,
  entries: requiredDefaultOnError(vecSkipError(zPlanEntry), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zPlanFile = object({
  id: zPlanId,
  uri: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zPlanMarkdown = object({
  id: zPlanId,
  content: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zPlanUpdateContent = union([
  zPlanItems.and(object({
    type: literal("items")
  })),
  zPlanFile.and(object({
    type: literal("file")
  })),
  zPlanMarkdown.and(object({
    type: literal("markdown")
  }))
]);
var zPlanUpdate = object({
  plan: zPlanUpdateContent,
  _meta: record(string2(), unknown()).nullish()
});
var zPlanRemoved = object({
  id: zPlanId,
  _meta: record(string2(), unknown()).nullish()
});
var zUnstructuredCommandInput = object({
  hint: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zAvailableCommandInput = zUnstructuredCommandInput;
var zAvailableCommand = object({
  name: string2(),
  description: string2(),
  input: defaultOnError(zAvailableCommandInput.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zAvailableCommandsUpdate = object({
  availableCommands: requiredDefaultOnError(vecSkipError(zAvailableCommand), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zCurrentModeUpdate = object({
  currentModeId: zSessionModeId,
  _meta: record(string2(), unknown()).nullish()
});
var zConfigOptionUpdate = object({
  configOptions: requiredDefaultOnError(vecSkipError(zSessionConfigOption), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionInfoUpdate = object({
  title: string2().nullish(),
  updatedAt: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zCost = object({
  amount: number2(),
  currency: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zUsageUpdate = object({
  used: number2(),
  size: number2(),
  cost: defaultOnError(zCost.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zSessionUpdate = union([
  zContentChunk.and(object({
    sessionUpdate: literal("user_message_chunk")
  })),
  zContentChunk.and(object({
    sessionUpdate: literal("agent_message_chunk")
  })),
  zContentChunk.and(object({
    sessionUpdate: literal("agent_thought_chunk")
  })),
  zToolCall.and(object({
    sessionUpdate: literal("tool_call")
  })),
  zToolCallUpdate.and(object({
    sessionUpdate: literal("tool_call_update")
  })),
  zPlan.and(object({
    sessionUpdate: literal("plan")
  })),
  zPlanUpdate.and(object({
    sessionUpdate: literal("plan_update")
  })),
  zPlanRemoved.and(object({
    sessionUpdate: literal("plan_removed")
  })),
  zAvailableCommandsUpdate.and(object({
    sessionUpdate: literal("available_commands_update")
  })),
  zCurrentModeUpdate.and(object({
    sessionUpdate: literal("current_mode_update")
  })),
  zConfigOptionUpdate.and(object({
    sessionUpdate: literal("config_option_update")
  })),
  zSessionInfoUpdate.and(object({
    sessionUpdate: literal("session_info_update")
  })),
  zUsageUpdate.and(object({
    sessionUpdate: literal("usage_update")
  }))
]);
var zSessionNotification = object({
  sessionId: zSessionId,
  update: zSessionUpdate,
  _meta: record(string2(), unknown()).nullish()
});
var zCompleteElicitationNotification = object({
  elicitationId: zElicitationId,
  _meta: record(string2(), unknown()).nullish()
});
var zMessageMcpNotification = object({
  connectionId: zMcpConnectionId,
  method: string2(),
  params: record(string2(), unknown()).nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zExtNotification = unknown();
var zAgentNotification = object({
  method: string2(),
  params: union([
    zSessionNotification,
    zCompleteElicitationNotification,
    zMessageMcpNotification,
    zExtNotification
  ]).nullish()
});
var zFileSystemCapabilities = object({
  readTextFile: boolean2().optional().default(false),
  writeTextFile: boolean2().optional().default(false),
  _meta: record(string2(), unknown()).nullish()
});
var zPlanCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zAuthCapabilities = object({
  terminal: boolean2().optional().default(false),
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationFormCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationUrlCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationCapabilities = object({
  form: defaultOnError(zElicitationFormCapabilities.nullish(), () => {
    return;
  }),
  url: defaultOnError(zElicitationUrlCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesJumpCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesRenameCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zNesSearchAndReplaceCapabilities = object({
  _meta: record(string2(), unknown()).nullish()
});
var zClientNesCapabilities = object({
  jump: defaultOnError(zNesJumpCapabilities.nullish(), () => {
    return;
  }),
  rename: defaultOnError(zNesRenameCapabilities.nullish(), () => {
    return;
  }),
  searchAndReplace: defaultOnError(zNesSearchAndReplaceCapabilities.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zClientCapabilities = object({
  fs: zFileSystemCapabilities.optional().default({ readTextFile: false, writeTextFile: false }),
  terminal: boolean2().optional().default(false),
  plan: defaultOnError(zPlanCapabilities.nullish(), () => {
    return;
  }),
  auth: zAuthCapabilities.optional().default({ terminal: false }),
  elicitation: defaultOnError(zElicitationCapabilities.nullish(), () => {
    return;
  }),
  nes: defaultOnError(zClientNesCapabilities.nullish(), () => {
    return;
  }),
  positionEncodings: defaultOnError(vecSkipError(zPositionEncodingKind).optional(), () => []),
  _meta: record(string2(), unknown()).nullish()
});
var zInitializeRequest = object({
  protocolVersion: zProtocolVersion,
  clientCapabilities: zClientCapabilities.optional().default({
    fs: { readTextFile: false, writeTextFile: false },
    terminal: false,
    auth: { terminal: false }
  }),
  clientInfo: defaultOnError(zImplementation.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zAuthenticateRequest = object({
  methodId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zListProvidersRequest = object({
  _meta: record(string2(), unknown()).nullish()
});
var zSetProviderRequest = object({
  id: string2(),
  apiType: zLlmProtocol,
  baseUrl: string2(),
  headers: record(string2(), string2()).optional(),
  _meta: record(string2(), unknown()).nullish()
});
var zDisableProviderRequest = object({
  id: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zLogoutRequest = object({
  _meta: record(string2(), unknown()).nullish()
});
var zHttpHeader = object({
  name: string2(),
  value: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zMcpServerHttp = object({
  name: string2(),
  url: string2(),
  headers: array(zHttpHeader),
  _meta: record(string2(), unknown()).nullish()
});
var zMcpServerSse = object({
  name: string2(),
  url: string2(),
  headers: array(zHttpHeader),
  _meta: record(string2(), unknown()).nullish()
});
var zMcpServerAcp = object({
  name: string2(),
  id: zMcpServerAcpId,
  _meta: record(string2(), unknown()).nullish()
});
var zMcpServerStdio = object({
  name: string2(),
  command: string2(),
  args: array(string2()),
  env: array(zEnvVariable),
  _meta: record(string2(), unknown()).nullish()
});
var zMcpServer = union([
  zMcpServerHttp.and(object({
    type: literal("http")
  })),
  zMcpServerSse.and(object({
    type: literal("sse")
  })),
  zMcpServerAcp.and(object({
    type: literal("acp")
  })),
  zMcpServerStdio
]);
var zNewSessionRequest = object({
  cwd: string2(),
  additionalDirectories: array(string2()).optional(),
  mcpServers: array(zMcpServer),
  _meta: record(string2(), unknown()).nullish()
});
var zLoadSessionRequest = object({
  mcpServers: array(zMcpServer),
  cwd: string2(),
  additionalDirectories: array(string2()).optional(),
  sessionId: zSessionId,
  _meta: record(string2(), unknown()).nullish()
});
var zListSessionsRequest = object({
  cwd: string2().nullish(),
  cursor: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zDeleteSessionRequest = object({
  sessionId: zSessionId,
  _meta: record(string2(), unknown()).nullish()
});
var zForkSessionRequest = object({
  sessionId: zSessionId,
  cwd: string2(),
  additionalDirectories: array(string2()).optional(),
  mcpServers: array(zMcpServer).optional(),
  _meta: record(string2(), unknown()).nullish()
});
var zResumeSessionRequest = object({
  sessionId: zSessionId,
  cwd: string2(),
  additionalDirectories: array(string2()).optional(),
  mcpServers: array(zMcpServer).optional(),
  _meta: record(string2(), unknown()).nullish()
});
var zCloseSessionRequest = object({
  sessionId: zSessionId,
  _meta: record(string2(), unknown()).nullish()
});
var zSetSessionModeRequest = object({
  sessionId: zSessionId,
  modeId: zSessionModeId,
  _meta: record(string2(), unknown()).nullish()
});
var zSetSessionConfigOptionRequest = intersection(union([
  object({
    value: boolean2(),
    type: literal("boolean")
  }),
  object({
    value: zSessionConfigValueId
  })
]), object({
  sessionId: zSessionId,
  configId: zSessionConfigId,
  _meta: record(string2(), unknown()).nullish()
}));
var zPromptRequest = object({
  sessionId: zSessionId,
  prompt: array(zContentBlock),
  _meta: record(string2(), unknown()).nullish()
});
var zWorkspaceFolder = object({
  uri: string2(),
  name: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesRepository = object({
  name: string2(),
  owner: string2(),
  remoteUrl: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zStartNesRequest = object({
  workspaceUri: string2().nullish(),
  workspaceFolders: defaultOnError(vecSkipError(zWorkspaceFolder).nullish(), () => {
    return;
  }),
  repository: defaultOnError(zNesRepository.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesTriggerKind = union([
  literal("automatic"),
  literal("diagnostic"),
  literal("manual")
]);
var zNesRecentFile = object({
  uri: string2(),
  languageId: string2(),
  text: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesExcerpt = object({
  startLine: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }),
  endLine: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }),
  text: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesRelatedSnippet = object({
  uri: string2(),
  excerpts: array(zNesExcerpt),
  _meta: record(string2(), unknown()).nullish()
});
var zNesEditHistoryEntry = object({
  uri: string2(),
  diff: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesUserAction = object({
  action: string2(),
  uri: string2(),
  position: zPosition,
  timestampMs: number2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesOpenFile = object({
  uri: string2(),
  languageId: string2(),
  visibleRange: defaultOnError(zRange.nullish(), () => {
    return;
  }),
  lastFocusedMs: defaultOnError(number2().nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zNesDiagnosticSeverity = union([
  literal("error"),
  literal("warning"),
  literal("information"),
  literal("hint")
]);
var zNesDiagnostic = object({
  uri: string2(),
  range: zRange,
  severity: zNesDiagnosticSeverity,
  message: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesSuggestContext = object({
  recentFiles: defaultOnError(vecSkipError(zNesRecentFile).nullish(), () => {
    return;
  }),
  relatedSnippets: defaultOnError(vecSkipError(zNesRelatedSnippet).nullish(), () => {
    return;
  }),
  editHistory: defaultOnError(vecSkipError(zNesEditHistoryEntry).nullish(), () => {
    return;
  }),
  userActions: defaultOnError(vecSkipError(zNesUserAction).nullish(), () => {
    return;
  }),
  openFiles: defaultOnError(vecSkipError(zNesOpenFile).nullish(), () => {
    return;
  }),
  diagnostics: defaultOnError(vecSkipError(zNesDiagnostic).nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zSuggestNesRequest = object({
  sessionId: zSessionId,
  uri: string2(),
  version: number2(),
  position: zPosition,
  selection: defaultOnError(zRange.nullish(), () => {
    return;
  }),
  triggerKind: zNesTriggerKind,
  context: defaultOnError(zNesSuggestContext.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zCloseNesRequest = object({
  sessionId: zSessionId,
  _meta: record(string2(), unknown()).nullish()
});
var zClientRequest = object({
  id: zRequestId,
  method: string2(),
  params: union([
    zInitializeRequest,
    zAuthenticateRequest,
    zListProvidersRequest,
    zSetProviderRequest,
    zDisableProviderRequest,
    zLogoutRequest,
    zNewSessionRequest,
    zLoadSessionRequest,
    zListSessionsRequest,
    zDeleteSessionRequest,
    zForkSessionRequest,
    zResumeSessionRequest,
    zCloseSessionRequest,
    zSetSessionModeRequest,
    zSetSessionConfigOptionRequest,
    zPromptRequest,
    zStartNesRequest,
    zSuggestNesRequest,
    zCloseNesRequest,
    zMessageMcpRequest,
    zExtRequest
  ]).nullish()
});
var zWriteTextFileResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zReadTextFileResponse = object({
  content: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zSelectedPermissionOutcome = object({
  optionId: zPermissionOptionId,
  _meta: record(string2(), unknown()).nullish()
});
var zRequestPermissionOutcome = union([
  object({
    outcome: literal("cancelled")
  }),
  zSelectedPermissionOutcome.and(object({
    outcome: literal("selected")
  }))
]);
var zRequestPermissionResponse = object({
  outcome: zRequestPermissionOutcome,
  _meta: record(string2(), unknown()).nullish()
});
var zCreateTerminalResponse = object({
  terminalId: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zTerminalExitStatus = object({
  exitCode: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  signal: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zTerminalOutputResponse = object({
  output: string2(),
  truncated: boolean2(),
  exitStatus: zTerminalExitStatus.nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zReleaseTerminalResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zWaitForTerminalExitResponse = object({
  exitCode: int().gte(0).max(4294967295, {
    error: "Invalid value: Expected uint32 to be <= 4294967295"
  }).nullish(),
  signal: string2().nullish(),
  _meta: record(string2(), unknown()).nullish()
});
var zKillTerminalResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zElicitationContentValue = union([
  string2(),
  number2(),
  number2(),
  boolean2(),
  array(string2())
]);
var zElicitationAcceptAction = object({
  content: record(string2(), zElicitationContentValue).nullish()
});
var zCreateElicitationResponse = intersection(union([
  zElicitationAcceptAction.and(object({
    action: literal("accept")
  })),
  object({
    action: literal("decline")
  }),
  object({
    action: literal("cancel")
  })
]), object({
  _meta: record(string2(), unknown()).nullish()
}));
var zConnectMcpResponse = object({
  connectionId: zMcpConnectionId,
  _meta: record(string2(), unknown()).nullish()
});
var zDisconnectMcpResponse = object({
  _meta: record(string2(), unknown()).nullish()
});
var zClientResponse = union([
  object({
    id: zRequestId,
    result: union([
      zWriteTextFileResponse,
      zReadTextFileResponse,
      zRequestPermissionResponse,
      zCreateTerminalResponse,
      zTerminalOutputResponse,
      zReleaseTerminalResponse,
      zWaitForTerminalExitResponse,
      zKillTerminalResponse,
      zCreateElicitationResponse,
      zConnectMcpResponse,
      zDisconnectMcpResponse,
      zExtResponse,
      zMessageMcpResponse
    ])
  }),
  object({
    id: zRequestId,
    error: zError
  })
]);
var zCancelNotification = object({
  sessionId: zSessionId,
  _meta: record(string2(), unknown()).nullish()
});
var zDidOpenDocumentNotification = object({
  sessionId: zSessionId,
  uri: string2(),
  languageId: string2(),
  version: number2(),
  text: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zTextDocumentContentChangeEvent = object({
  range: zRange.nullish(),
  text: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zDidChangeDocumentNotification = object({
  sessionId: zSessionId,
  uri: string2(),
  version: number2(),
  contentChanges: array(zTextDocumentContentChangeEvent),
  _meta: record(string2(), unknown()).nullish()
});
var zDidCloseDocumentNotification = object({
  sessionId: zSessionId,
  uri: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zDidSaveDocumentNotification = object({
  sessionId: zSessionId,
  uri: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zDidFocusDocumentNotification = object({
  sessionId: zSessionId,
  uri: string2(),
  version: number2(),
  position: zPosition,
  visibleRange: zRange,
  _meta: record(string2(), unknown()).nullish()
});
var zAcceptNesNotification = object({
  sessionId: zSessionId,
  id: string2(),
  _meta: record(string2(), unknown()).nullish()
});
var zNesRejectReason = union([
  literal("rejected"),
  literal("ignored"),
  literal("replaced"),
  literal("cancelled")
]);
var zRejectNesNotification = object({
  sessionId: zSessionId,
  id: string2(),
  reason: defaultOnError(zNesRejectReason.nullish(), () => {
    return;
  }),
  _meta: record(string2(), unknown()).nullish()
});
var zClientNotification = object({
  method: string2(),
  params: union([
    zCancelNotification,
    zDidOpenDocumentNotification,
    zDidChangeDocumentNotification,
    zDidCloseDocumentNotification,
    zDidSaveDocumentNotification,
    zDidFocusDocumentNotification,
    zAcceptNesNotification,
    zRejectNesNotification,
    zMessageMcpNotification,
    zExtNotification
  ]).nullish()
});
var zCancelRequestNotification = object({
  requestId: zRequestId,
  _meta: record(string2(), unknown()).nullish()
});
// node_modules/@agentclientprotocol/sdk/dist/stream.js
function ndJsonStream(output, input) {
  const textEncoder = new TextEncoder;
  const textDecoder = new TextDecoder;
  const readable = new ReadableStream({
    async start(controller) {
      let content = "";
      const reader = input.getReader();
      try {
        while (true) {
          const { value, done } = await reader.read();
          if (done) {
            content += textDecoder.decode();
            break;
          }
          if (!value) {
            continue;
          }
          content += textDecoder.decode(value, { stream: true });
          const lines = content.split(`
`);
          content = lines.pop() || "";
          for (const line of lines) {
            const trimmedLine = line.trim();
            if (trimmedLine) {
              try {
                const message = JSON.parse(trimmedLine);
                controller.enqueue(message);
              } catch (err) {
                console.error("Failed to parse JSON message:", trimmedLine, err);
              }
            }
          }
        }
        const trimmedLine = content.trim();
        if (trimmedLine) {
          try {
            const message = JSON.parse(trimmedLine);
            controller.enqueue(message);
          } catch (err) {
            console.error("Failed to parse JSON message:", trimmedLine, err);
          }
        }
      } catch (err) {
        controller.error(err);
        return;
      } finally {
        reader.releaseLock();
      }
      controller.close();
    }
  });
  const writable = new WritableStream({
    async write(message) {
      const content = JSON.stringify(message) + `
`;
      const writer = output.getWriter();
      try {
        await writer.write(textEncoder.encode(content));
      } finally {
        writer.releaseLock();
      }
    }
  });
  return { readable, writable };
}

// node_modules/@agentclientprotocol/sdk/dist/acp.js
function emptyObjectResponse(response) {
  return response ?? {};
}
function rejectedPromise(error) {
  const promise = Promise.reject(error);
  promise.catch(() => {});
  return promise;
}

class AgentSideConnection {
  connection;
  constructor(toAgent, stream2) {
    const agent = toAgent(this);
    const requestHandler = async (method, params) => {
      switch (method) {
        case AGENT_METHODS.initialize: {
          const validatedParams = zInitializeRequest.parse(params);
          return agent.initialize(validatedParams);
        }
        case AGENT_METHODS.session_new: {
          const validatedParams = zNewSessionRequest.parse(params);
          return agent.newSession(validatedParams);
        }
        case AGENT_METHODS.session_load: {
          if (!agent.loadSession) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zLoadSessionRequest.parse(params);
          return agent.loadSession(validatedParams);
        }
        case AGENT_METHODS.session_list: {
          if (!agent.listSessions) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zListSessionsRequest.parse(params);
          return agent.listSessions(validatedParams);
        }
        case AGENT_METHODS.session_delete: {
          if (!agent.deleteSession) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zDeleteSessionRequest.parse(params);
          const result = await agent.deleteSession(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.session_fork: {
          if (!agent.unstable_forkSession) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zForkSessionRequest.parse(params);
          return agent.unstable_forkSession(validatedParams);
        }
        case AGENT_METHODS.session_resume: {
          if (!agent.resumeSession) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zResumeSessionRequest.parse(params);
          return agent.resumeSession(validatedParams);
        }
        case AGENT_METHODS.session_close: {
          if (!agent.closeSession) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zCloseSessionRequest.parse(params);
          const result = await agent.closeSession(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.session_set_mode: {
          if (!agent.setSessionMode) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zSetSessionModeRequest.parse(params);
          const result = await agent.setSessionMode(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.authenticate: {
          const validatedParams = zAuthenticateRequest.parse(params);
          const result = await agent.authenticate(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.providers_list: {
          if (!agent.unstable_listProviders) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zListProvidersRequest.parse(params);
          return agent.unstable_listProviders(validatedParams);
        }
        case AGENT_METHODS.providers_set: {
          if (!agent.unstable_setProvider) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zSetProviderRequest.parse(params);
          const result = await agent.unstable_setProvider(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.providers_disable: {
          if (!agent.unstable_disableProvider) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zDisableProviderRequest.parse(params);
          const result = await agent.unstable_disableProvider(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.logout: {
          if (!agent.logout) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zLogoutRequest.parse(params);
          const result = await agent.logout(validatedParams);
          return result ?? {};
        }
        case AGENT_METHODS.session_prompt: {
          const validatedParams = zPromptRequest.parse(params);
          return agent.prompt(validatedParams);
        }
        case AGENT_METHODS.session_set_config_option: {
          if (!agent.setSessionConfigOption) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zSetSessionConfigOptionRequest.parse(params);
          return agent.setSessionConfigOption(validatedParams);
        }
        case AGENT_METHODS.nes_start: {
          if (!agent.unstable_startNes) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zStartNesRequest.parse(params);
          return agent.unstable_startNes(validatedParams);
        }
        case AGENT_METHODS.nes_suggest: {
          if (!agent.unstable_suggestNes) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zSuggestNesRequest.parse(params);
          return agent.unstable_suggestNes(validatedParams);
        }
        case AGENT_METHODS.nes_close: {
          if (!agent.unstable_closeNes) {
            throw RequestError.methodNotFound(method);
          }
          const validatedParams = zCloseNesRequest.parse(params);
          const result = await agent.unstable_closeNes(validatedParams);
          return result ?? {};
        }
        default:
          if (agent.extMethod) {
            return agent.extMethod(method, params);
          }
          throw RequestError.methodNotFound(method);
      }
    };
    const notificationHandler = async (method, params) => {
      switch (method) {
        case AGENT_METHODS.session_cancel: {
          const validatedParams = zCancelNotification.parse(params);
          return agent.cancel(validatedParams);
        }
        case AGENT_METHODS.document_did_open: {
          if (!agent.unstable_didOpenDocument)
            return;
          const validatedParams = zDidOpenDocumentNotification.parse(params);
          return agent.unstable_didOpenDocument(validatedParams);
        }
        case AGENT_METHODS.document_did_change: {
          if (!agent.unstable_didChangeDocument)
            return;
          const validatedParams = zDidChangeDocumentNotification.parse(params);
          return agent.unstable_didChangeDocument(validatedParams);
        }
        case AGENT_METHODS.document_did_close: {
          if (!agent.unstable_didCloseDocument)
            return;
          const validatedParams = zDidCloseDocumentNotification.parse(params);
          return agent.unstable_didCloseDocument(validatedParams);
        }
        case AGENT_METHODS.document_did_save: {
          if (!agent.unstable_didSaveDocument)
            return;
          const validatedParams = zDidSaveDocumentNotification.parse(params);
          return agent.unstable_didSaveDocument(validatedParams);
        }
        case AGENT_METHODS.document_did_focus: {
          if (!agent.unstable_didFocusDocument)
            return;
          const validatedParams = zDidFocusDocumentNotification.parse(params);
          return agent.unstable_didFocusDocument(validatedParams);
        }
        case AGENT_METHODS.nes_accept: {
          if (!agent.unstable_acceptNes)
            return;
          const validatedParams = zAcceptNesNotification.parse(params);
          return agent.unstable_acceptNes(validatedParams);
        }
        case AGENT_METHODS.nes_reject: {
          if (!agent.unstable_rejectNes)
            return;
          const validatedParams = zRejectNesNotification.parse(params);
          return agent.unstable_rejectNes(validatedParams);
        }
        default:
          if (agent.extNotification) {
            return agent.extNotification(method, params);
          }
          throw RequestError.methodNotFound(method);
      }
    };
    this.connection = new Connection(requestHandler, notificationHandler, stream2);
  }
  sessionUpdate(params) {
    return this.connection.sendNotification(CLIENT_METHODS.session_update, params);
  }
  requestPermission(params) {
    return this.connection.sendRequest(CLIENT_METHODS.session_request_permission, params);
  }
  readTextFile(params) {
    return this.connection.sendRequest(CLIENT_METHODS.fs_read_text_file, params);
  }
  writeTextFile(params) {
    return this.connection.sendRequest(CLIENT_METHODS.fs_write_text_file, params, emptyObjectResponse);
  }
  createTerminal(params) {
    return this.connection.sendRequest(CLIENT_METHODS.terminal_create, params, (response) => new TerminalHandle(response.terminalId, params.sessionId, this.connection));
  }
  unstable_createElicitation(params) {
    return this.connection.sendRequest(CLIENT_METHODS.elicitation_create, params);
  }
  unstable_completeElicitation(params) {
    return this.connection.sendNotification(CLIENT_METHODS.elicitation_complete, params);
  }
  extMethod(method, params) {
    return this.connection.sendRequest(method, params);
  }
  extNotification(method, params) {
    return this.connection.sendNotification(method, params);
  }
  get signal() {
    return this.connection.signal;
  }
  get closed() {
    return this.connection.closed;
  }
}

class TerminalHandle {
  id;
  sessionId;
  connection;
  constructor(id, sessionId, conn) {
    this.id = id;
    this.sessionId = sessionId;
    this.connection = conn;
  }
  currentOutput() {
    return this.connection.sendRequest(CLIENT_METHODS.terminal_output, {
      sessionId: this.sessionId,
      terminalId: this.id
    });
  }
  waitForExit() {
    return this.connection.sendRequest(CLIENT_METHODS.terminal_wait_for_exit, {
      sessionId: this.sessionId,
      terminalId: this.id
    });
  }
  kill() {
    return this.connection.sendRequest(CLIENT_METHODS.terminal_kill, {
      sessionId: this.sessionId,
      terminalId: this.id
    }, emptyObjectResponse);
  }
  release() {
    return this.connection.sendRequest(CLIENT_METHODS.terminal_release, {
      sessionId: this.sessionId,
      terminalId: this.id
    }, emptyObjectResponse);
  }
  async[Symbol.asyncDispose]() {
    await this.release();
  }
}
class Connection {
  pendingResponses = new Map;
  nextRequestId = 0;
  requestHandler;
  notificationHandler;
  stream;
  writeQueue = Promise.resolve();
  abortController = new AbortController;
  closedPromise;
  constructor(requestHandler, notificationHandler, stream2) {
    this.requestHandler = requestHandler;
    this.notificationHandler = notificationHandler;
    this.stream = stream2;
    this.closedPromise = new Promise((resolve) => {
      this.abortController.signal.addEventListener("abort", () => resolve());
    });
    this.receive();
  }
  get signal() {
    return this.abortController.signal;
  }
  get closed() {
    return this.closedPromise;
  }
  async receive() {
    let closeError = undefined;
    try {
      const reader = this.stream.readable.getReader();
      try {
        while (!this.abortController.signal.aborted) {
          const { value: message, done } = await reader.read();
          if (done) {
            break;
          }
          if (!message) {
            continue;
          }
          try {
            this.processMessage(message);
          } catch (err) {
            console.error("Unexpected error during message processing:", message, err);
            if ("id" in message && message.id !== undefined) {
              this.sendMessage({
                jsonrpc: "2.0",
                id: message.id,
                error: {
                  code: -32700,
                  message: "Parse error"
                }
              });
            }
          }
        }
      } finally {
        reader.releaseLock();
      }
    } catch (error) {
      closeError = error;
    } finally {
      this.close(closeError);
    }
  }
  close(error) {
    if (this.abortController.signal.aborted) {
      return;
    }
    const closeError = error ?? new Error("ACP connection closed");
    for (const pendingResponse of this.pendingResponses.values()) {
      pendingResponse.reject(closeError);
    }
    this.pendingResponses.clear();
    this.abortController.abort(closeError);
  }
  async processMessage(message) {
    if ("method" in message && "id" in message) {
      const response = await this.tryCallRequestHandler(message.method, message.params);
      if ("error" in response) {
        console.error("Error handling request", message, response.error);
      }
      await this.sendMessage({
        jsonrpc: "2.0",
        id: message.id,
        ...response
      });
    } else if ("method" in message) {
      const response = await this.tryCallNotificationHandler(message.method, message.params);
      if ("error" in response) {
        console.error("Error handling notification", message, response.error);
      }
    } else if ("id" in message) {
      this.handleResponse(message);
    } else {
      console.error("Invalid message", { message });
    }
  }
  async tryCallRequestHandler(method, params) {
    try {
      const result = await this.requestHandler(method, params);
      return { result: result ?? null };
    } catch (error) {
      if (error instanceof RequestError) {
        return error.toResult();
      }
      if (error instanceof ZodError) {
        return RequestError.invalidParams(error.format()).toResult();
      }
      let details;
      if (error instanceof Error) {
        details = error.message;
      } else if (typeof error === "object" && error != null && "message" in error && typeof error.message === "string") {
        details = error.message;
      }
      try {
        return RequestError.internalError(details ? JSON.parse(details) : {}).toResult();
      } catch {
        return RequestError.internalError({ details }).toResult();
      }
    }
  }
  async tryCallNotificationHandler(method, params) {
    try {
      await this.notificationHandler(method, params);
      return { result: null };
    } catch (error) {
      if (error instanceof RequestError) {
        return error.toResult();
      }
      if (error instanceof ZodError) {
        return RequestError.invalidParams(error.format()).toResult();
      }
      let details;
      if (error instanceof Error) {
        details = error.message;
      } else if (typeof error === "object" && error != null && "message" in error && typeof error.message === "string") {
        details = error.message;
      }
      try {
        return RequestError.internalError(details ? JSON.parse(details) : {}).toResult();
      } catch {
        return RequestError.internalError({ details }).toResult();
      }
    }
  }
  handleResponse(response) {
    const pendingResponse = this.pendingResponses.get(response.id);
    if (pendingResponse) {
      if ("result" in response) {
        pendingResponse.resolve(response.result);
      } else if ("error" in response) {
        const { code, message, data } = response.error;
        pendingResponse.reject(new RequestError(code, message, data));
      }
      this.pendingResponses.delete(response.id);
    } else {
      console.error("Got response to unknown request", response.id);
    }
  }
  sendRequest(method, params, mapResponse) {
    if (this.abortController.signal.aborted) {
      return rejectedPromise(this.closedReason());
    }
    const id = this.nextRequestId++;
    const responsePromise = new Promise((resolve, reject) => {
      this.pendingResponses.set(id, {
        resolve: (response) => {
          try {
            resolve(mapResponse ? mapResponse(response) : response);
          } catch (error) {
            reject(error);
          }
        },
        reject
      });
    });
    responsePromise.catch(() => {});
    this.sendMessage({ jsonrpc: "2.0", id, method, params });
    return responsePromise;
  }
  sendNotification(method, params) {
    if (this.abortController.signal.aborted) {
      return rejectedPromise(this.closedReason());
    }
    return this.sendMessage({ jsonrpc: "2.0", method, params });
  }
  closedReason() {
    return this.abortController.signal.reason ?? new Error("ACP connection closed");
  }
  async sendMessage(message) {
    this.writeQueue = this.writeQueue.then(async () => {
      const writer = this.stream.writable.getWriter();
      try {
        await writer.write(message);
      } finally {
        writer.releaseLock();
      }
    }).catch((error) => {
      this.close(error);
    });
    return this.writeQueue;
  }
}

class RequestError extends Error {
  code;
  data;
  constructor(code, message, data) {
    super(message);
    this.code = code;
    this.name = "RequestError";
    this.data = data;
  }
  static parseError(data, additionalMessage) {
    return new RequestError(-32700, `Parse error${additionalMessage ? `: ${additionalMessage}` : ""}`, data);
  }
  static invalidRequest(data, additionalMessage) {
    return new RequestError(-32600, `Invalid request${additionalMessage ? `: ${additionalMessage}` : ""}`, data);
  }
  static methodNotFound(method) {
    return new RequestError(-32601, `"Method not found": ${method}`, {
      method
    });
  }
  static invalidParams(data, additionalMessage) {
    return new RequestError(-32602, `Invalid params${additionalMessage ? `: ${additionalMessage}` : ""}`, data);
  }
  static internalError(data, additionalMessage) {
    return new RequestError(-32603, `Internal error${additionalMessage ? `: ${additionalMessage}` : ""}`, data);
  }
  static authRequired(data, additionalMessage) {
    return new RequestError(-32000, `Authentication required${additionalMessage ? `: ${additionalMessage}` : ""}`, data);
  }
  static resourceNotFound(uri) {
    return new RequestError(-32002, `Resource not found${uri ? `: ${uri}` : ""}`, uri && { uri });
  }
  toResult() {
    return {
      error: {
        code: this.code,
        message: this.message,
        data: this.data
      }
    };
  }
  toErrorResponse() {
    return {
      code: this.code,
      message: this.message,
      data: this.data
    };
  }
}

// node_modules/pi-acp/dist/index.js
var import_cross_spawn = __toESM(require_cross_spawn(), 1);
import { readFileSync as readFileSync2 } from "fs";
import { isAbsolute, resolve as resolvePath } from "path";
import { spawn } from "child_process";
import * as readline from "readline";
import { StringDecoder } from "string_decoder";
import { platform } from "os";
import { mkdirSync, readFileSync, writeFileSync } from "fs";
import { dirname } from "path";
import { homedir } from "os";
import { join } from "path";
import { readdirSync, readFileSync as readFileSync4, statSync, openSync, readSync, closeSync, existsSync as existsSync2 } from "fs";
import { join as join3, resolve as resolve2, isAbsolute as isAbsolute2 } from "path";
import { StringDecoder as StringDecoder2 } from "string_decoder";
import { existsSync, readFileSync as readFileSync3 } from "fs";
import { homedir as homedir2 } from "os";
import { join as join2, resolve } from "path";
var import_cross_spawn2 = __toESM(require_cross_spawn(), 1);
import { isAbsolute as isAbsolute3 } from "path";
import { existsSync as existsSync3, readFileSync as readFileSync5, realpathSync, readdirSync as readdirSync2, unlinkSync } from "fs";
import { join as join4, dirname as dirname2 } from "path";
import { spawnSync } from "child_process";
import { fileURLToPath } from "url";
var PI_SETUP_METHOD_ID = "pi_terminal_login";
function getAuthMethods(opts) {
  const supportsTerminalAuthMeta = opts?.supportsTerminalAuthMeta ?? true;
  const method = {
    id: PI_SETUP_METHOD_ID,
    name: "Launch pi in the terminal",
    description: "Start pi in an interactive terminal to configure API keys or login",
    type: "terminal",
    args: ["--terminal-login"],
    env: {}
  };
  if (supportsTerminalAuthMeta) {
    const launch = terminalAuthLaunchSpec();
    method._meta = {
      ...method._meta ?? {},
      "terminal-auth": {
        ...launch,
        label: "Launch pi"
      }
    };
  }
  return [method];
}
function terminalAuthLaunchSpec() {
  const argv0 = process.argv[0] || "node";
  const argv1 = process.argv[1];
  if (argv1 && argv0) {
    const isNode = argv0.includes("node");
    const isJs = argv1.endsWith(".js");
    if (isNode && isJs) {
      return { command: argv0, args: [argv1, "--terminal-login"] };
    }
  }
  return { command: "pi-acp", args: ["--terminal-login"] };
}
function defaultPiCommand() {
  return platform() === "win32" ? "pi.cmd" : "pi";
}
function getPiCommand(override) {
  return override ?? defaultPiCommand();
}
function shouldUseShellForPiCommand(cmd) {
  if (platform() !== "win32")
    return false;
  const normalized = cmd.trim().toLowerCase();
  return normalized.endsWith(".cmd") || normalized.endsWith(".bat");
}
var PiRpcSpawnError = class extends Error {
  code;
  constructor(message, opts) {
    super(message);
    this.name = "PiRpcSpawnError";
    this.code = opts?.code;
    this.cause = opts?.cause;
  }
};
var ESC = String.fromCharCode(27);
var CSI = String.fromCharCode(155);
var ANSI_ESCAPE_REGEX = new RegExp(`[${ESC}${CSI}][[\\]()#;?]*(?:[0-9]{1,4}(?:;[0-9]{0,4})*)?[0-9A-ORZcf-nqry=><]`, "g");
var STDERR_TAIL_LINES = 10;
var STDERR_DRAIN_TIMEOUT_MS = 250;
var delay = (ms) => new Promise((resolve3) => setTimeout(resolve3, ms));
var stderrErrorsIgnored = false;
function writeStderr(text) {
  if (!stderrErrorsIgnored) {
    process.stderr.on("error", () => {});
    stderrErrorsIgnored = true;
  }
  if (process.stderr.destroyed || !process.stderr.writable)
    return;
  try {
    process.stderr.write(text);
  } catch {}
}
function stripAnsi(s) {
  return s.replace(ANSI_ESCAPE_REGEX, "");
}
var SESSION_STATS_TIMEOUT_MS = 1000;
var PiRpcProcess = class _PiRpcProcess {
  child;
  pending = /* @__PURE__ */ new Map;
  eventHandlers = [];
  earlyEvents = [];
  preludeLines = [];
  stderrTail = [];
  terminalError = null;
  exitHandlers = [];
  constructor(child) {
    this.child = child;
    const stderrTag = `[pi ${child.pid ?? "?"}]`;
    const stderrLines = readline.createInterface({ input: child.stderr });
    stderrLines.on("line", (line) => {
      const cleaned = stripAnsi(line).trimEnd();
      if (!cleaned)
        return;
      writeStderr(`${stderrTag} ${cleaned}
`);
      this.stderrTail.push(cleaned);
      if (this.stderrTail.length > STDERR_TAIL_LINES)
        this.stderrTail.shift();
    });
    const stderrDrained = new Promise((resolve3) => stderrLines.once("close", resolve3));
    const decoder = new StringDecoder("utf8");
    let partial = [];
    const onLine = (line) => {
      if (line.endsWith("\r"))
        line = line.slice(0, -1);
      if (this.terminalError || !line.trim())
        return;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        const cleaned = stripAnsi(String(line)).trimEnd();
        if (cleaned) {
          this.preludeLines.push(cleaned);
          writeStderr(`${stderrTag} ${cleaned}
`);
        }
        return;
      }
      if (msg?.type === "response") {
        const id = typeof msg.id === "string" ? msg.id : undefined;
        if (id !== undefined)
          this.pending.get(id)?.resolve(msg);
        return;
      }
      if (this.earlyEvents) {
        this.earlyEvents.push(msg);
        return;
      }
      for (const h of this.eventHandlers)
        h(msg);
    };
    const takeLine = (tail) => {
      partial.push(tail);
      const line = partial.join("");
      partial = [];
      return line;
    };
    child.stdout.on("data", (chunk) => {
      const text = decoder.write(chunk);
      let start = 0;
      let nl;
      while ((nl = text.indexOf(`
`, start)) !== -1) {
        onLine(takeLine(text.slice(start, nl)));
        start = nl + 1;
      }
      if (start < text.length)
        partial.push(text.slice(start));
    });
    child.stdout.on("end", () => {
      const line = takeLine(decoder.end());
      if (line)
        onLine(line);
    });
    let exitReason;
    let stdinError;
    let finishing = false;
    const finishWithStderrTail = () => {
      if (finishing)
        return;
      finishing = true;
      Promise.race([stderrDrained, delay(STDERR_DRAIN_TIMEOUT_MS)]).then(() => {
        const reason = exitReason ?? stdinError?.message ?? "pi process exited";
        const tail = this.stderrTail.length ? `:
${this.stderrTail.join(`
`)}` : "";
        this.finish(new Error(`${reason}${tail}`, { cause: stdinError }));
      });
    };
    child.on("exit", (code, signal) => {
      exitReason = `pi process exited (code=${code}, signal=${signal})`;
      finishWithStderrTail();
    });
    child.stdin.on("error", (err) => {
      stdinError = err;
      finishWithStderrTail();
    });
    child.on("error", (err) => this.finish(err));
  }
  static async spawn(params) {
    const cmd = getPiCommand(params.piCommand);
    const args = ["--mode", "rpc", "--no-themes"];
    if (params.sessionPath)
      args.push("--session", params.sessionPath);
    const start = shouldUseShellForPiCommand(cmd) ? import_cross_spawn.default : spawn;
    const child = start(cmd, args, {
      cwd: params.cwd,
      stdio: "pipe",
      env: process.env
    });
    try {
      await new Promise((resolve3, reject) => {
        const onSpawn = () => {
          cleanup();
          resolve3();
        };
        const onError = (err) => {
          cleanup();
          reject(err);
        };
        const cleanup = () => {
          child.off("spawn", onSpawn);
          child.off("error", onError);
        };
        child.once("spawn", onSpawn);
        child.once("error", onError);
      });
    } catch (e) {
      const code = typeof e?.code === "string" ? e.code : undefined;
      if (code === "ENOENT") {
        throw new PiRpcSpawnError(`Could not start pi: executable not found (command: ${cmd}). Pi needs to be installed before it can run in ACP clients. Install it via \`npm install -g @earendil-works/pi-coding-agent\` or ensure \`pi\` is on your PATH. Then try again.`, { code, cause: e });
      }
      if (code === "EACCES") {
        throw new PiRpcSpawnError(`Could not start pi: permission denied (command: ${cmd}).`, { code, cause: e });
      }
      throw new PiRpcSpawnError(`Could not start pi (command: ${cmd}).`, { code, cause: e });
    }
    const proc = new _PiRpcProcess(child);
    try {
      const state = await proc.getState();
      const sessionFile = typeof state?.sessionFile === "string" ? state.sessionFile : null;
      if (sessionFile) {
        const { mkdirSync: mkdirSync2 } = await import("fs");
        const { dirname: dirname3 } = await import("path");
        mkdirSync2(dirname3(sessionFile), { recursive: true });
      }
    } catch {}
    return proc;
  }
  onEvent(handler) {
    this.eventHandlers.push(handler);
    if (this.eventHandlers.length === 1 && this.earlyEvents) {
      queueMicrotask(() => {
        const early = this.earlyEvents ?? [];
        this.earlyEvents = null;
        for (const ev of early)
          for (const h of this.eventHandlers)
            h(ev);
      });
    }
    return () => {
      this.eventHandlers = this.eventHandlers.filter((h) => h !== handler);
    };
  }
  onExit(handler) {
    if (this.terminalError)
      handler(this.terminalError);
    else
      this.exitHandlers.push(handler);
    return () => {
      this.exitHandlers = this.exitHandlers.filter((h) => h !== handler);
    };
  }
  finish(error) {
    if (this.terminalError)
      return;
    this.terminalError = error;
    for (const pending of this.pending.values())
      pending.reject(error);
    this.pending.clear();
    for (const handler of this.exitHandlers)
      handler(error);
    this.exitHandlers = [];
    this.eventHandlers = [];
  }
  dispose(signal = "SIGTERM") {
    this.finish(new Error("pi process disposed"));
    if (this.child.killed)
      return;
    try {
      this.child.kill(signal);
    } catch {}
  }
  consumePreludeLines() {
    const lines = this.preludeLines.splice(0, this.preludeLines.length);
    return lines;
  }
  async prompt(message, images = []) {
    const res = await this.request({ type: "prompt", message, images });
    if (!res.success)
      throw new Error(`pi prompt failed: ${res.error ?? JSON.stringify(res.data)}`);
    const disposition = res.data && typeof res.data === "object" && "disposition" in res.data ? res.data.disposition : undefined;
    return disposition === "started" || disposition === "queued" || disposition === "handled" ? disposition : undefined;
  }
  async steer(message, images = []) {
    const res = await this.request({ type: "steer", message, images });
    if (!res.success)
      throw new Error(`pi steer failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async clearQueue() {
    const res = await this.request({ type: "clear_queue" });
    if (!res.success)
      throw new Error(`pi clear_queue failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async abort() {
    const res = await this.request({ type: "abort" });
    if (!res.success)
      throw new Error(`pi abort failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async getState() {
    const res = await this.request({ type: "get_state" });
    if (!res.success)
      throw new Error(`pi get_state failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data;
  }
  async getAvailableModels() {
    const res = await this.request({ type: "get_available_models" });
    if (!res.success)
      throw new Error(`pi get_available_models failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data;
  }
  async setModel(provider, modelId) {
    const res = await this.request({ type: "set_model", provider, modelId });
    if (!res.success)
      throw new Error(`pi set_model failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data;
  }
  async getAvailableThinkingLevels() {
    const res = await this.request({ type: "get_available_thinking_levels" });
    if (!res.success)
      throw new Error(`pi get_available_thinking_levels failed: ${res.error ?? JSON.stringify(res.data)}`);
    const data = res.data;
    const levels = data && typeof data === "object" && "levels" in data ? data.levels : undefined;
    if (!Array.isArray(levels) || levels.length === 0 || !levels.every((level) => typeof level === "string" && level.length > 0)) {
      throw new Error("pi get_available_thinking_levels returned invalid levels");
    }
    return levels;
  }
  async setThinkingLevel(level) {
    const res = await this.request({ type: "set_thinking_level", level });
    if (!res.success)
      throw new Error(`pi set_thinking_level failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async setFollowUpMode(mode) {
    const res = await this.request({ type: "set_follow_up_mode", mode });
    if (!res.success)
      throw new Error(`pi set_follow_up_mode failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async setSteeringMode(mode) {
    const res = await this.request({ type: "set_steering_mode", mode });
    if (!res.success)
      throw new Error(`pi set_steering_mode failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async compact(customInstructions) {
    const res = await this.request({ type: "compact", customInstructions });
    if (!res.success)
      throw new Error(`pi compact failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data;
  }
  async setAutoCompaction(enabled) {
    const res = await this.request({ type: "set_auto_compaction", enabled });
    if (!res.success)
      throw new Error(`pi set_auto_compaction failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async getSessionStats(timeoutMs) {
    const res = await this.request({ type: "get_session_stats" }, { timeoutMs });
    if (!res.success)
      throw new Error(`pi get_session_stats failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data ?? {};
  }
  async setSessionName(name) {
    const res = await this.request({ type: "set_session_name", name });
    if (!res.success)
      throw new Error(`pi set_session_name failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async exportHtml(outputPath) {
    const res = await this.request({ type: "export_html", outputPath });
    if (!res.success)
      throw new Error(`pi export_html failed: ${res.error ?? JSON.stringify(res.data)}`);
    const data = res.data;
    return { path: String(data?.path ?? "") };
  }
  async switchSession(sessionPath) {
    const res = await this.request({ type: "switch_session", sessionPath });
    if (!res.success)
      throw new Error(`pi switch_session failed: ${res.error ?? JSON.stringify(res.data)}`);
  }
  async getMessages() {
    const res = await this.request({ type: "get_messages" });
    if (!res.success)
      throw new Error(`pi get_messages failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data;
  }
  async getCommands(timeoutMs) {
    const res = await this.request({ type: "get_commands" }, { timeoutMs });
    if (!res.success)
      throw new Error(`pi get_commands failed: ${res.error ?? JSON.stringify(res.data)}`);
    return res.data;
  }
  async sendExtensionUiResponse(response) {
    await this.writeLine(`${JSON.stringify({ type: "extension_ui_response", ...response })}
`);
  }
  request(cmd, opts) {
    const id = crypto.randomUUID();
    const withId = { ...cmd, id };
    const timeoutMs = opts?.timeoutMs;
    const line = `${JSON.stringify(withId)}
`;
    return new Promise((resolve3, reject) => {
      let timer;
      const drop = () => {
        if (timer !== undefined) {
          clearTimeout(timer);
          timer = undefined;
        }
        return this.pending.delete(id);
      };
      this.pending.set(id, {
        resolve: (res) => {
          drop();
          resolve3(res);
        },
        reject: (error) => {
          drop();
          reject(error);
        }
      });
      if (timeoutMs !== undefined) {
        timer = setTimeout(() => {
          timer = undefined;
          if (!this.pending.delete(id))
            return;
          reject(new Error(`pi ${cmd.type} timed out after ${timeoutMs}ms`));
        }, timeoutMs);
        timer.unref?.();
      }
      this.writeLine(line).catch((error) => {
        if (!drop())
          return;
        reject(error);
      });
    });
  }
  writeLine(line) {
    if (this.terminalError)
      return Promise.reject(this.terminalError);
    return new Promise((resolve3, reject) => {
      try {
        this.child.stdin.write(line, (error) => {
          if (error) {
            reject(error);
            return;
          }
          resolve3();
        });
      } catch (error) {
        reject(error);
      }
    });
  }
};
var FALLBACK = "The agent could not complete the request. No error details were provided.";
var AUTH_FAILURE_PATTERNS = [
  /\b401\b|\bunauthorized\b|\bauthentication(?:_error|\s+(?:failed|required))\b/i,
  /\b(?:invalid|incorrect|expired|missing|revoked)\s+(?:api[ _-]?key|(?:(?:authentication|access|refresh|auth)\s+)?token|credentials?)\b/i,
  /\b(?:api[ _-]?key|token|credentials?)\s+(?:(?:is|has|was)\s+)?(?:invalid|incorrect|expired|missing|revoked|required|not (?:valid|found|configured|set|provided))\b/i,
  /\bno\s+(?:api[ _-]?key|credentials?)\b/i
];
function messageOf(value) {
  if (typeof value === "string")
    return value.trim() || undefined;
  if (value && typeof value === "object" && "message" in value && typeof value.message === "string") {
    return value.message.trim() || undefined;
  }
  return;
}
function toPromptError(error) {
  if (error instanceof RequestError)
    return error;
  let message = messageOf(error) ?? FALLBACK;
  const match = message.match(/^(?:(?<status>\d{3}):?\s+)?(?<body>\{[\s\S]*\})$/);
  if (match?.groups) {
    const { status, body } = match.groups;
    try {
      const parsed = JSON.parse(body);
      const nested = parsed && typeof parsed === "object" && "error" in parsed ? parsed.error : undefined;
      message = `${status ? `${status}: ` : ""}${messageOf(nested) ?? messageOf(parsed) ?? FALLBACK}`;
    } catch {}
  }
  const authRequired = AUTH_FAILURE_PATTERNS.some((pattern) => pattern.test(message));
  message = message.length > 4000 ? `${message.slice(0, 4000)}...` : message;
  if (authRequired)
    return RequestError.authRequired({ authMethods: getAuthMethods() }, message);
  return RequestError.internalError(undefined, message);
}
function getPiAcpDir() {
  return join(homedir(), ".pi", "pi-acp");
}
function getPiAcpSessionMapPath() {
  return join(getPiAcpDir(), "session-map.json");
}
function ensureParentDir(path) {
  mkdirSync(dirname(path), { recursive: true });
}
function loadFile(path) {
  try {
    const raw = readFileSync(path, "utf-8");
    const parsed = JSON.parse(raw);
    if (parsed?.version !== 1 || typeof parsed.sessions !== "object" || !parsed.sessions) {
      return { version: 1, sessions: {} };
    }
    return parsed;
  } catch {
    return { version: 1, sessions: {} };
  }
}
function saveFile(path, data) {
  ensureParentDir(path);
  writeFileSync(path, JSON.stringify(data, null, 2) + `
`, "utf-8");
}
var SessionStore = class {
  path;
  constructor(path = getPiAcpSessionMapPath()) {
    this.path = path;
  }
  get(sessionId) {
    const db = loadFile(this.path);
    return db.sessions[sessionId] ?? null;
  }
  upsert(entry) {
    const db = loadFile(this.path);
    db.sessions[entry.sessionId] = {
      sessionId: entry.sessionId,
      cwd: entry.cwd,
      sessionFile: entry.sessionFile,
      updatedAt: (/* @__PURE__ */ new Date()).toISOString()
    };
    saveFile(this.path, db);
  }
  delete(sessionId) {
    const db = loadFile(this.path);
    if (!db.sessions[sessionId])
      return;
    delete db.sessions[sessionId];
    saveFile(this.path, db);
  }
};
function isBashTool(toolName) {
  return toolName.toLowerCase() === "bash";
}
function bashCommand(value) {
  const record = value;
  const command = record?.command ?? record?.cmd ?? record?.args?.command ?? record?.args?.cmd ?? record?.input?.command ?? record?.input?.cmd ?? record?.rawInput?.command ?? record?.rawInput?.cmd ?? record?.toolInput?.command ?? record?.toolInput?.cmd ?? record?.details?.command ?? record?.details?.cmd;
  return typeof command === "string" && command.trim() ? command : undefined;
}
function bashResultText(result) {
  const record = result;
  const content = record?.content;
  if (Array.isArray(content)) {
    const texts = content.map((c) => {
      const block = c;
      return block.type === "text" && typeof block.text === "string" ? block.text : "";
    }).filter(Boolean);
    if (texts.length)
      return texts.join("");
  }
  const details = record?.details;
  const stdout = (typeof details?.stdout === "string" ? details.stdout : undefined) ?? (typeof record?.stdout === "string" ? record.stdout : undefined) ?? (typeof details?.output === "string" ? details.output : undefined) ?? (typeof record?.output === "string" ? record.output : undefined);
  const stderr = (typeof details?.stderr === "string" ? details.stderr : undefined) ?? (typeof record?.stderr === "string" ? record.stderr : undefined);
  return [stdout, stderr].filter((part) => typeof part === "string" && part.length > 0).join(`
`);
}
function bashExitCode(result, isError) {
  const record = result;
  const details = record?.details;
  const exitCode = details?.exitCode ?? record?.exitCode ?? details?.code ?? record?.code;
  return typeof exitCode === "number" ? exitCode : isError ? 1 : 0;
}
function bashOutputDelta(previous, next) {
  return next.startsWith(previous) ? next.slice(previous.length) : next;
}
function bashTerminalContent(toolCallId) {
  return [{ type: "terminal", terminalId: toolCallId }];
}
function bashTerminalInfoMeta(toolCallId, cwd) {
  return { terminal_info: { terminal_id: toolCallId, cwd } };
}
function bashTerminalOutputMeta(toolCallId, data) {
  return { terminal_output: { terminal_id: toolCallId, data } };
}
function bashTerminalExitMeta(toolCallId, exitCode) {
  return { terminal_exit: { terminal_id: toolCallId, exit_code: exitCode, signal: null } };
}
function toolResultToText(result) {
  if (!result)
    return "";
  const details = result?.details;
  const diff = details?.diff;
  if (typeof diff === "string" && diff.trim()) {
    return diff;
  }
  const content = result.content;
  if (Array.isArray(content)) {
    const texts = content.map((c) => c?.type === "text" && typeof c.text === "string" ? c.text : "").filter(Boolean);
    if (texts.length)
      return texts.join("");
  }
  const stdout = (typeof details?.stdout === "string" ? details.stdout : undefined) ?? (typeof result?.stdout === "string" ? result.stdout : undefined) ?? (typeof details?.output === "string" ? details.output : undefined) ?? (typeof result?.output === "string" ? result.output : undefined);
  const stderr = (typeof details?.stderr === "string" ? details.stderr : undefined) ?? (typeof result?.stderr === "string" ? result.stderr : undefined);
  const exitCode = (typeof details?.exitCode === "number" ? details.exitCode : undefined) ?? (typeof result?.exitCode === "number" ? result.exitCode : undefined) ?? (typeof details?.code === "number" ? details.code : undefined) ?? (typeof result?.code === "number" ? result.code : undefined);
  if (typeof stdout === "string" && stdout.trim() || typeof stderr === "string" && stderr.trim()) {
    const parts = [];
    if (typeof stdout === "string" && stdout.trim())
      parts.push(stdout);
    if (typeof stderr === "string" && stderr.trim())
      parts.push(`stderr:
${stderr}`);
    if (typeof exitCode === "number")
      parts.push(`exit code: ${exitCode}`);
    return parts.join(`

`).trimEnd();
  }
  try {
    return JSON.stringify(result, null, 2);
  } catch {
    return String(result);
  }
}
function normalizePiMessageText(content) {
  if (typeof content === "string")
    return content;
  if (!Array.isArray(content))
    return "";
  return content.map((c) => c?.type === "text" && typeof c.text === "string" ? c.text : "").filter(Boolean).join("");
}
function normalizePiAssistantText(content) {
  if (!Array.isArray(content))
    return "";
  return content.map((c) => c?.type === "text" && typeof c.text === "string" ? c.text : "").filter(Boolean).join("");
}
function displayedCustomMessageText(message) {
  if (!message || typeof message !== "object")
    return "";
  const m = message;
  if (m.role !== "custom" || m.display !== true)
    return "";
  const text = normalizePiMessageText(m.content).trim();
  return text ? `

${text}

` : "";
}
function isSavedCustomMessage(saved, live) {
  if (!saved || typeof saved !== "object" || !live || typeof live !== "object")
    return false;
  const s = saved;
  const l = live;
  return s.role === "custom" && l.role === "custom" && s.customType === l.customType && typeof s.timestamp === "number" && typeof l.timestamp === "number" && s.timestamp >= l.timestamp && normalizePiMessageText(s.content) === normalizePiMessageText(l.content);
}
var CONFIRM_PERMISSION_OPTIONS = [
  { optionId: "yes", name: "Yes", kind: "allow_once" },
  { optionId: "no", name: "No", kind: "reject_once" }
];
var EXTENSION_UI_RAW_INPUT_KEYS = ["title", "message", "options", "placeholder", "prefill"];
var CHOICE_OPTION_PREFIX = "choice-";
function toUsageUpdate(stats) {
  const used = stats?.contextUsage?.tokens;
  const size = stats?.contextUsage?.contextWindow;
  if (typeof used !== "number" || !Number.isSafeInteger(used) || used < 0)
    return null;
  if (typeof size !== "number" || !Number.isSafeInteger(size) || size <= 0)
    return null;
  const cost = stats?.cost;
  if (typeof cost !== "number" || !Number.isFinite(cost) || cost <= 0)
    return { sessionUpdate: "usage_update", used, size };
  return { sessionUpdate: "usage_update", used, size, cost: { amount: cost, currency: "USD" } };
}
async function waitAtMost(promise, ms) {
  let timer;
  try {
    await Promise.race([promise, new Promise((resolve3) => timer = setTimeout(resolve3, ms))]);
  } finally {
    clearTimeout(timer);
  }
}
function answerHoldMsFromEnv() {
  const raw = process.env.PI_ACP_THINK_HOLD_MS?.trim();
  const ms = raw ? Number(raw) : NaN;
  return Number.isFinite(ms) && ms >= 0 ? Math.min(ms, 2147483647) : 200;
}
var DECLINE_OPTION_NAME = /^\s*(?:no|deny|denied|reject|decline|cancel|abort|refuse|disallow|block|not now)\b/i;
var NEGATED_APPROVAL_OPTION_NAME = /^\s*(?:do not|don['\u2019]?t|never)\s+(?:allow|approve|accept|run|proceed|continue)\b/i;
function toPermissionOptionKind(name) {
  return DECLINE_OPTION_NAME.test(name) || NEGATED_APPROVAL_OPTION_NAME.test(name) ? "reject_once" : "allow_once";
}
function findUniqueLineNumber(text, needle) {
  if (!needle)
    return;
  const first = text.indexOf(needle);
  if (first < 0)
    return;
  const second = text.indexOf(needle, first + needle.length);
  if (second >= 0)
    return;
  let line = 1;
  for (let i = 0;i < first; i += 1) {
    if (text.charCodeAt(i) === 10)
      line += 1;
  }
  return line;
}
function getToolPath(args) {
  const record = args;
  if (typeof record?.path === "string")
    return record.path;
  if (typeof record?.file_path === "string")
    return record.file_path;
  return;
}
function getParsedEdits(args) {
  const record = args;
  const parsed = [];
  if (typeof record?.oldText === "string" && typeof record?.newText === "string") {
    parsed.push({ oldText: record.oldText, newText: record.newText });
  }
  let edits = record?.edits;
  if (typeof edits === "string") {
    try {
      edits = JSON.parse(edits);
    } catch {
      edits = undefined;
    }
  }
  if (Array.isArray(edits)) {
    for (const edit of edits) {
      const item = edit;
      if (typeof item?.oldText === "string" && typeof item?.newText === "string") {
        parsed.push({ oldText: item.oldText, newText: item.newText });
      }
    }
  }
  return parsed;
}
function getEditOldTexts(args) {
  const record = args;
  const oldTexts = getParsedEdits(args).map((edit) => edit.oldText);
  if (typeof record?.oldText === "string" && !oldTexts.includes(record.oldText))
    oldTexts.push(record.oldText);
  let edits = record?.edits;
  if (typeof edits === "string") {
    try {
      edits = JSON.parse(edits);
    } catch {
      edits = undefined;
    }
  }
  if (Array.isArray(edits)) {
    for (const edit of edits) {
      const oldText = edit?.oldText;
      if (typeof oldText === "string" && !oldTexts.includes(oldText))
        oldTexts.push(oldText);
    }
  }
  return oldTexts;
}
function toToolCallLocations(toolName, args, cwd, line) {
  const path = getToolPath(args);
  if (!path)
    return;
  if (toolName === "read") {
    const offset = args.offset;
    line = typeof offset === "number" && Number.isSafeInteger(offset) && offset > 0 ? offset : undefined;
  }
  const resolvedPath = isAbsolute(path) ? path : resolvePath(cwd, path);
  return [{ path: resolvedPath, ...typeof line === "number" ? { line } : {} }];
}
var SessionManager = class {
  sessions = /* @__PURE__ */ new Map;
  store = new SessionStore;
  disposeAll() {
    for (const [id] of this.sessions)
      this.close(id);
  }
  maybeGet(sessionId) {
    return this.sessions.get(sessionId);
  }
  close(sessionId) {
    const s = this.sessions.get(sessionId);
    if (!s)
      return;
    s.dispose();
    this.sessions.delete(sessionId);
  }
  async create(params) {
    let proc;
    try {
      proc = await PiRpcProcess.spawn({
        cwd: params.cwd,
        piCommand: params.piCommand
      });
    } catch (e) {
      if (e instanceof PiRpcSpawnError) {
        throw RequestError.internalError({ code: e.code }, e.message);
      }
      throw e;
    }
    let state = null;
    try {
      state = await proc.getState();
    } catch {
      state = null;
    }
    const sessionId = typeof state?.sessionId === "string" ? state.sessionId : crypto.randomUUID();
    const sessionFile = typeof state?.sessionFile === "string" ? state.sessionFile : null;
    if (sessionFile) {
      this.store.upsert({ sessionId, cwd: params.cwd, sessionFile });
    }
    const session = new PiAcpSession({
      sessionId,
      cwd: params.cwd,
      mcpServers: params.mcpServers,
      proc,
      conn: params.conn,
      autoTitle: true,
      announced: false
    });
    this.sessions.set(sessionId, session);
    return session;
  }
  get(sessionId) {
    const s = this.sessions.get(sessionId);
    if (!s)
      throw RequestError.invalidParams(`Unknown sessionId: ${sessionId}`);
    return s;
  }
  getOrCreate(sessionId, params) {
    const existing = this.sessions.get(sessionId);
    if (existing) {
      if (existing.proc !== params.proc)
        params.proc.dispose();
      return existing;
    }
    const session = new PiAcpSession({
      sessionId,
      cwd: params.cwd,
      mcpServers: params.mcpServers,
      proc: params.proc,
      conn: params.conn,
      autoTitle: false,
      announced: false
    });
    this.sessions.set(sessionId, session);
    return session;
  }
};
var PiAcpSession = class _PiAcpSession {
  sessionId;
  cwd;
  mcpServers;
  startupInfo = null;
  announced;
  heldUpdates = [];
  announcedSignal = (() => {
    let resolve3 = () => {};
    const promise = new Promise((r) => resolve3 = r);
    return { promise, resolve: resolve3 };
  })();
  startupInfoSent = false;
  initialTitlePending;
  lastPublishedTitle;
  titleUpdateQueue = Promise.resolve();
  proc;
  conn;
  cancelRequested = false;
  cancelCount = 0;
  pendingTurn = null;
  untrackedRun = false;
  steersInFlight = /* @__PURE__ */ new Set;
  disposed = false;
  terminalError = null;
  get isClosed() {
    return this.disposed || this.terminalError !== null;
  }
  unsubscribeEvents = () => {};
  unsubscribeExit = () => {};
  turnQueue = [];
  currentToolCalls = /* @__PURE__ */ new Map;
  fileSnapshots = /* @__PURE__ */ new Map;
  fileMutationToolCallIds = /* @__PURE__ */ new Set;
  bashToolCallIds = /* @__PURE__ */ new Set;
  toolCallsAwaitingOutput = /* @__PURE__ */ new Set;
  toolCallsHeldByDialog = /* @__PURE__ */ new Set;
  openExtensionDialogs = 0;
  bashOutputSnapshots = /* @__PURE__ */ new Map;
  lastEmit = Promise.resolve();
  emitQueueDepth = 0;
  deliveryLatencyMs = null;
  deltaBuffer = null;
  deltaFlushTimer = null;
  static deltaFlushMinMs = 100;
  static deltaFlushMaxMs = 250;
  static deltaFlushMaxChars = 16384;
  lastUsageUpdate = null;
  usageRequestsRunning = false;
  usageWaiters = [];
  usageVersion = 0;
  currentUsageRequest = null;
  answerHoldMs = answerHoldMsFromEnv();
  messageHasThinking = false;
  answerShown = false;
  heldAnswer = "";
  heldAnswerIndex;
  heldAnswerSince = 0;
  answerHoldTimer = null;
  constructor(opts) {
    this.sessionId = opts.sessionId;
    this.cwd = opts.cwd;
    this.mcpServers = opts.mcpServers;
    this.proc = opts.proc;
    this.conn = opts.conn;
    this.initialTitlePending = opts.autoTitle ?? false;
    this.announced = opts.announced ?? true;
    if (this.announced)
      this.announcedSignal.resolve();
    this.unsubscribeEvents = this.proc.onEvent((ev) => this.handlePiEvent(ev));
    this.unsubscribeExit = this.proc.onExit?.((error) => this.fail(error)) ?? (() => {});
  }
  dispose() {
    if (this.disposed)
      return;
    this.disposed = true;
    this.cancelRequested = true;
    this.unsubscribeEvents();
    this.unsubscribeExit();
    this.settleTurns();
    this.proc.dispose?.();
  }
  settleTurns(error) {
    this.announcedSignal.resolve();
    this.releaseAnswer();
    const turns = [...this.pendingTurn ? [this.pendingTurn] : [], ...this.turnQueue.splice(0)];
    this.pendingTurn = null;
    this.emit({ sessionUpdate: "session_info_update", _meta: { piAcp: { queueDepth: 0, running: false } } });
    const delivered = this.flushEmits();
    for (const turn of turns) {
      if (error)
        delivered.then(() => turn.reject(error));
      else
        turn.resolve("cancelled");
    }
  }
  fail(error) {
    if (this.disposed || this.terminalError)
      return;
    this.failUnfinishedToolCalls();
    this.terminalError = toPromptError(error);
    this.settleTurns(this.cancelRequested ? undefined : this.terminalError);
  }
  setStartupInfo(text) {
    this.startupInfo = text;
    this.startupInfoSent = false;
  }
  sendStartupInfoIfPending() {
    if (this.startupInfoSent || !this.startupInfo)
      return;
    this.startupInfoSent = true;
    this.emit({
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: this.startupInfo }
    });
  }
  async prompt(message, images = [], title) {
    if (this.terminalError)
      throw this.terminalError;
    if (this.disposed)
      throw RequestError.invalidParams(`Session is closed: ${this.sessionId}`);
    if (!this.announced) {
      const cancelCount = this.cancelCount;
      await this.announcedSignal.promise;
      if (this.terminalError)
        throw this.terminalError;
      if (this.disposed)
        throw RequestError.invalidParams(`Session is closed: ${this.sessionId}`);
      if (this.cancelCount !== cancelCount)
        return "cancelled";
    }
    const turnPromise = new Promise((resolve3, reject) => {
      const queued = { message, images, title, resolve: resolve3, reject };
      if (this.pendingTurn || this.untrackedRun) {
        this.turnQueue.push(queued);
        this.emit({
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text: `Queued message (position ${this.turnQueue.length}).`
          }
        });
        this.emit({
          sessionUpdate: "session_info_update",
          _meta: { piAcp: { queueDepth: this.turnQueue.length, running: true } }
        });
        return;
      }
      this.startTurn(queued);
    });
    return turnPromise;
  }
  get isRunning() {
    if (this.cancelRequested)
      return false;
    return this.untrackedRun || this.pendingTurn !== null && !this.pendingTurn.piSettled;
  }
  async steer(message, images = []) {
    const steer = this.proc.steer(message, images);
    this.steersInFlight.add(steer);
    try {
      await steer;
    } finally {
      this.steersInFlight.delete(steer);
    }
  }
  async cancel() {
    this.cancelRequested = true;
    this.cancelCount++;
    if (this.turnQueue.length) {
      const queued = this.turnQueue.splice(0, this.turnQueue.length);
      for (const t of queued)
        t.resolve("cancelled");
      this.emit({
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "Cleared queued prompts." }
      });
      this.emit({
        sessionUpdate: "session_info_update",
        _meta: { piAcp: { queueDepth: 0, running: Boolean(this.pendingTurn) || this.untrackedRun } }
      });
    }
    const steers = [...this.steersInFlight];
    const clear = () => this.proc.clearQueue().catch(() => {});
    const cleared = steers.length ? Promise.allSettled(steers).then(clear) : this.pendingTurn || this.untrackedRun ? clear() : undefined;
    await Promise.all([cleared, this.proc.abort()]);
  }
  async setSessionName(name) {
    return this.enqueueTitleUpdate(async () => {
      await this.proc.setSessionName(name);
      this.publishTitle(name);
    });
  }
  enqueueTitleUpdate(update) {
    const result = this.titleUpdateQueue.then(update);
    this.titleUpdateQueue = result.catch(() => {});
    return result;
  }
  publishTitle(title, updatedAt = (/* @__PURE__ */ new Date()).toISOString()) {
    if (this.lastPublishedTitle === title)
      return this.lastEmit;
    this.lastPublishedTitle = title;
    this.emit({
      sessionUpdate: "session_info_update",
      title,
      ...updatedAt ? { updatedAt } : {}
    });
    return this.lastEmit;
  }
  async maybeAutoTitle(title) {
    if (!this.initialTitlePending || !title)
      return;
    this.initialTitlePending = false;
    try {
      await this.enqueueTitleUpdate(async () => {
        const state = await this.proc.getState();
        const currentTitle = typeof state?.sessionName === "string" ? state.sessionName.trim() : "";
        if (currentTitle) {
          this.publishTitle(currentTitle);
          return;
        }
        if (this.lastPublishedTitle)
          return;
        await this.proc.setSessionName(title);
        this.publishTitle(title);
      });
    } catch {}
  }
  announce(replayedHistory = []) {
    if (this.announced)
      return;
    this.flushDeltaBuffer();
    this.announced = true;
    this.sendStartupInfoIfPending();
    const replayed = [...replayedHistory];
    for (const { update, customMessage } of this.heldUpdates.splice(0)) {
      const saved = customMessage ? replayed.findIndex((m) => isSavedCustomMessage(m, customMessage)) : -1;
      if (saved === -1)
        this.emitImmediate(update);
      else
        replayed.splice(saved, 1);
    }
    this.announcedSignal.resolve();
  }
  emitImmediate(update, customMessage) {
    if (this.disposed)
      return;
    if (!this.announced) {
      this.heldUpdates.push({ update, customMessage });
      return;
    }
    this.emitQueueDepth += 1;
    this.lastEmit = this.lastEmit.then(async () => {
      if (this.disposed)
        return;
      const startedAt = Date.now();
      await this.conn.sessionUpdate({
        sessionId: this.sessionId,
        update
      });
      const elapsed = Date.now() - startedAt;
      this.deliveryLatencyMs = this.deliveryLatencyMs === null ? elapsed : this.deliveryLatencyMs * 0.75 + elapsed * 0.25;
    }).catch(() => {}).finally(() => {
      this.emitQueueDepth = Math.max(0, this.emitQueueDepth - 1);
    });
  }
  deltaFlushDelayMs() {
    const pressure = Math.max(this.emitQueueDepth, Math.ceil((this.deliveryLatencyMs ?? 0) / 20));
    return Math.min(_PiAcpSession.deltaFlushMaxMs, _PiAcpSession.deltaFlushMinMs * Math.max(1, pressure));
  }
  flushDeltaBuffer() {
    if (this.deltaFlushTimer) {
      clearTimeout(this.deltaFlushTimer);
      this.deltaFlushTimer = null;
    }
    const buffered = this.deltaBuffer;
    this.deltaBuffer = null;
    if (!buffered)
      return;
    this.emitImmediate({
      sessionUpdate: buffered.sessionUpdate,
      content: { type: "text", text: buffered.text }
    });
  }
  emitDelta(sessionUpdate, text) {
    if (!text)
      return;
    if (this.deltaBuffer && this.deltaBuffer.sessionUpdate !== sessionUpdate)
      this.flushDeltaBuffer();
    if (!this.deltaBuffer && !this.deltaFlushTimer && this.emitQueueDepth === 0) {
      this.emitImmediate({ sessionUpdate, content: { type: "text", text } });
      this.deltaFlushTimer = setTimeout(() => this.flushDeltaBuffer(), this.deltaFlushDelayMs());
      return;
    }
    if (!this.deltaBuffer)
      this.deltaBuffer = { sessionUpdate, text: "" };
    this.deltaBuffer.text += text;
    if (this.deltaBuffer.text.length >= _PiAcpSession.deltaFlushMaxChars) {
      this.flushDeltaBuffer();
      return;
    }
    if (!this.deltaFlushTimer) {
      this.deltaFlushTimer = setTimeout(() => this.flushDeltaBuffer(), this.deltaFlushDelayMs());
    }
  }
  emit(update, customMessage) {
    this.flushDeltaBuffer();
    this.emitImmediate(update, customMessage);
  }
  async flushEmits() {
    this.flushDeltaBuffer();
    await this.lastEmit;
  }
  async publishContextUsage() {
    this.usageVersion++;
    this.lastUsageUpdate = null;
    await waitAtMost(this.refreshContextUsage(), SESSION_STATS_TIMEOUT_MS);
    await this.flushEmits();
  }
  refreshContextUsage() {
    const current = this.currentUsageRequest;
    if (current && current.version === this.usageVersion)
      return current.done;
    const done = new Promise((resolve3) => this.usageWaiters.push(resolve3));
    if (!this.usageRequestsRunning)
      this.runUsageRequests();
    return done;
  }
  async runUsageRequests() {
    this.usageRequestsRunning = true;
    try {
      while (this.usageWaiters.length) {
        const waiters = this.usageWaiters.splice(0);
        if (!this.disposed && !this.terminalError) {
          const done = this.publishUsageIfChanged();
          this.currentUsageRequest = { version: this.usageVersion, done };
          await done;
          this.currentUsageRequest = null;
        }
        for (const resolve3 of waiters)
          resolve3();
      }
    } finally {
      this.usageRequestsRunning = false;
    }
  }
  async publishUsageIfChanged() {
    try {
      if (typeof this.proc.getSessionStats !== "function")
        return;
      const update = toUsageUpdate(await this.proc.getSessionStats(SESSION_STATS_TIMEOUT_MS));
      const key = update && JSON.stringify(update);
      if (!update || key === this.lastUsageUpdate)
        return;
      this.lastUsageUpdate = key;
      this.emit(update);
    } catch {}
  }
  settleTurnGuarded(turn, handled = false) {
    this.settleTurn(turn, handled).catch((err) => this.fail(err instanceof Error ? err : new Error(String(err))));
  }
  async settleTurn(turn, handled = false) {
    if (this.pendingTurn !== turn || handled && turn.modelStarted)
      return;
    this.releaseAnswer();
    await waitAtMost(this.refreshContextUsage(), SESSION_STATS_TIMEOUT_MS);
    await this.flushEmits();
    if (this.disposed || this.terminalError || this.pendingTurn !== turn)
      return;
    if (handled && turn.modelStarted)
      return;
    if (!this.cancelRequested && turn.error) {
      this.settleTurns(turn.error);
      return;
    }
    const reason = this.cancelRequested ? "cancelled" : turn.completionReason;
    turn.resolve(reason);
    this.pendingTurn = null;
    if (!this.untrackedRun)
      this.startNextQueuedTurn();
  }
  startNextQueuedTurn() {
    const next = this.turnQueue.shift();
    if (next) {
      this.emit({
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: `Starting queued message. (${this.turnQueue.length} remaining)` }
      });
      this.startTurn(next);
    } else {
      this.emit({
        sessionUpdate: "session_info_update",
        _meta: { piAcp: { queueDepth: 0, running: false } }
      });
    }
  }
  emitBashToolCall(params) {
    this.bashToolCallIds.add(params.toolCallId);
    this.emit({
      sessionUpdate: params.sessionUpdate,
      toolCallId: params.toolCallId,
      title: bashCommand(params.args) ?? params.toolName,
      kind: "execute",
      status: params.status,
      locations: params.locations,
      ...params.includeTerminal ? { content: bashTerminalContent(params.toolCallId) } : {},
      ...params.includeTerminal ? { _meta: bashTerminalInfoMeta(params.toolCallId, this.cwd) } : {}
    });
  }
  emitBashOutputUpdate(params) {
    const text = bashResultText(params.result);
    const previous = this.bashOutputSnapshots.get(params.toolCallId) ?? "";
    const delta = bashOutputDelta(previous, text);
    this.bashOutputSnapshots.set(params.toolCallId, text);
    this.emit({
      sessionUpdate: "tool_call_update",
      toolCallId: params.toolCallId,
      status: params.status,
      _meta: {
        ...delta ? bashTerminalOutputMeta(params.toolCallId, delta) : {},
        ...params.status === "completed" || params.status === "failed" ? bashTerminalExitMeta(params.toolCallId, bashExitCode(params.result, Boolean(params.isError))) : {}
      }
    });
  }
  releaseAnswer() {
    if (this.answerHoldTimer)
      clearTimeout(this.answerHoldTimer);
    this.answerHoldTimer = null;
    this.heldAnswerIndex = undefined;
    const text = this.heldAnswer;
    this.heldAnswer = "";
    if (!text)
      return;
    this.answerShown = true;
    this.emit({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } });
  }
  holdAnswer() {
    if (this.answerHoldTimer)
      clearTimeout(this.answerHoldTimer);
    const left = this.heldAnswerSince + 5 * this.answerHoldMs - Date.now();
    this.answerHoldTimer = setTimeout(() => this.releaseAnswer(), Math.max(0, Math.min(this.answerHoldMs, left)));
  }
  failUnfinishedToolCalls() {
    for (const toolCallId of [...this.currentToolCalls.keys()]) {
      this.emit({ sessionUpdate: "tool_call_update", toolCallId, status: "failed" });
      this.cleanupToolCall(toolCallId);
    }
  }
  cleanupToolCall(toolCallId) {
    this.currentToolCalls.delete(toolCallId);
    this.toolCallsAwaitingOutput.delete(toolCallId);
    this.toolCallsHeldByDialog.delete(toolCallId);
    this.fileSnapshots.delete(toolCallId);
    this.fileMutationToolCallIds.delete(toolCallId);
    this.bashToolCallIds.delete(toolCallId);
    this.bashOutputSnapshots.delete(toolCallId);
  }
  startTurn(t) {
    this.cancelRequested = false;
    const turn = {
      modelStarted: false,
      title: t.title,
      resolve: t.resolve,
      reject: t.reject,
      completionReason: "end_turn"
    };
    this.pendingTurn = turn;
    this.maybeAutoTitle(t.title);
    this.emit({
      sessionUpdate: "session_info_update",
      _meta: { piAcp: { queueDepth: this.turnQueue.length, running: true } }
    });
    this.proc.prompt(t.message, t.images).then((disposition) => {
      if (disposition === "handled")
        this.settleTurnGuarded(turn, true);
    }, (err) => {
      if (this.disposed || this.terminalError || this.pendingTurn !== turn)
        return;
      const error = toPromptError(err);
      this.settleTurns(this.cancelRequested ? undefined : error);
    });
  }
  handlePiEvent(ev) {
    if (this.disposed || this.terminalError)
      return;
    const type = String(ev.type ?? "");
    if (type !== "message_update")
      this.releaseAnswer();
    switch (type) {
      case "message_start": {
        this.messageHasThinking = false;
        this.answerShown = false;
        break;
      }
      case "message_end": {
        this.usageVersion++;
        this.refreshContextUsage();
        const message = ev.message;
        const customText = displayedCustomMessageText(message);
        if (customText) {
          this.emit({ sessionUpdate: "agent_message_chunk", content: { type: "text", text: customText } }, message);
        }
        if (!this.pendingTurn || this.pendingTurn.piSettled || !message || typeof message !== "object" || !("role" in message) || message.role !== "assistant")
          break;
        const reason = stringProp(message, "stopReason");
        this.pendingTurn.completionReason = reason === "length" ? "max_tokens" : "end_turn";
        if (reason === "error")
          this.pendingTurn.error = toPromptError(stringProp(message, "errorMessage"));
        else if (reason === "aborted")
          this.cancelRequested = true;
        else if (reason)
          this.pendingTurn.error = undefined;
        break;
      }
      case "session_info_changed": {
        const name = ev.name;
        if (typeof name === "string" || name === undefined)
          this.publishTitle(name ?? null);
        break;
      }
      case "message_update": {
        const ame = ev.assistantMessageEvent;
        if (ame?.type === "text_delta" && typeof ame.delta === "string") {
          if (this.answerShown || !this.messageHasThinking || this.answerHoldMs === 0) {
            this.answerShown = true;
            this.emitDelta("agent_message_chunk", ame.delta);
          } else {
            if (!this.heldAnswer) {
              this.heldAnswerIndex = typeof ame.contentIndex === "number" ? ame.contentIndex : undefined;
              this.heldAnswerSince = Date.now();
            }
            this.heldAnswer += ame.delta;
            if (!this.answerHoldTimer)
              this.holdAnswer();
          }
          break;
        }
        if (ame?.type === "thinking_delta" && typeof ame.delta === "string") {
          this.messageHasThinking = true;
          const newBlock = typeof ame.contentIndex === "number" && this.heldAnswerIndex !== undefined && ame.contentIndex > this.heldAnswerIndex;
          if (newBlock)
            this.releaseAnswer();
          this.emitDelta("agent_thought_chunk", ame.delta);
          if (this.answerHoldTimer)
            this.holdAnswer();
          break;
        }
        if (ame?.type === "toolcall_start" || ame?.type === "toolcall_delta" || ame?.type === "toolcall_end") {
          this.releaseAnswer();
          const toolCall = ame?.toolCall ?? ame?.partial?.content?.[ame?.contentIndex ?? 0] ?? (ame.type === "toolcall_start" ? { id: ame.id, name: ame.toolName } : undefined);
          const toolCallId = String(toolCall?.id ?? "");
          const toolName = String(toolCall?.name ?? "tool");
          if (toolCallId) {
            const rawInput = toolCall?.arguments && typeof toolCall.arguments === "object" ? toolCall.arguments : (() => {
              const s = String(toolCall?.partialArgs ?? "");
              if (!s)
                return;
              try {
                return JSON.parse(s);
              } catch {
                return { partialArgs: s };
              }
            })();
            const locations = ame.type === "toolcall_end" ? toToolCallLocations(toolName, rawInput, this.cwd) : undefined;
            const existingStatus = this.currentToolCalls.get(toolCallId);
            const status = existingStatus ?? "pending";
            if (isBashTool(toolName)) {
              if (!existingStatus)
                this.currentToolCalls.set(toolCallId, "pending");
              this.emitBashToolCall({
                sessionUpdate: existingStatus ? "tool_call_update" : "tool_call",
                toolCallId,
                toolName,
                args: rawInput,
                status,
                locations,
                includeTerminal: !existingStatus
              });
            } else if (!existingStatus) {
              this.currentToolCalls.set(toolCallId, "pending");
              this.emit({
                sessionUpdate: "tool_call",
                toolCallId,
                title: toolName,
                kind: toToolKind(toolName),
                status,
                locations,
                rawInput
              });
            } else {
              this.emit({
                sessionUpdate: "tool_call_update",
                toolCallId,
                status,
                locations,
                rawInput
              });
            }
          }
          break;
        }
        break;
      }
      case "tool_execution_start": {
        const toolCallId = String(ev.toolCallId ?? crypto.randomUUID());
        const toolName = String(ev.toolName ?? "tool");
        const args = ev.args;
        this.toolCallsAwaitingOutput.add(toolCallId);
        let line;
        if (isBashTool(toolName)) {
          const locations2 = toToolCallLocations(toolName, args, this.cwd);
          const existingStatus = this.currentToolCalls.get(toolCallId);
          this.currentToolCalls.set(toolCallId, "in_progress");
          this.emitBashToolCall({
            sessionUpdate: existingStatus ? "tool_call_update" : "tool_call",
            toolCallId,
            toolName,
            args,
            status: "in_progress",
            locations: locations2,
            includeTerminal: !existingStatus
          });
          break;
        }
        const isFileMutation = toolName === "edit" || toolName === "write";
        let snapshotOldText;
        if (isFileMutation) {
          this.fileMutationToolCallIds.add(toolCallId);
          const p = getToolPath(args);
          if (p) {
            try {
              const abs = isAbsolute(p) ? p : resolvePath(this.cwd, p);
              snapshotOldText = readFileSync2(abs, "utf8");
              this.fileSnapshots.set(toolCallId, { path: p, oldText: snapshotOldText });
              if (toolName === "edit") {
                for (const needle of getEditOldTexts(args)) {
                  line = findUniqueLineNumber(snapshotOldText, needle);
                  if (typeof line === "number")
                    break;
                }
              }
            } catch {
              snapshotOldText = null;
              this.fileSnapshots.set(toolCallId, { path: p, oldText: null });
            }
          }
        }
        const locations = toToolCallLocations(toolName, args, this.cwd, line);
        if (!this.currentToolCalls.has(toolCallId)) {
          this.currentToolCalls.set(toolCallId, "in_progress");
          this.emit({
            sessionUpdate: "tool_call",
            toolCallId,
            title: toolName,
            kind: toToolKind(toolName),
            status: "in_progress",
            locations,
            rawInput: args
          });
        } else {
          this.currentToolCalls.set(toolCallId, "in_progress");
          this.emit({
            sessionUpdate: "tool_call_update",
            toolCallId,
            status: "in_progress",
            locations,
            rawInput: args
          });
        }
        break;
      }
      case "tool_execution_update": {
        const toolCallId = String(ev.toolCallId ?? "");
        if (!toolCallId)
          break;
        this.toolCallsAwaitingOutput.delete(toolCallId);
        this.toolCallsHeldByDialog.delete(toolCallId);
        if (this.currentToolCalls.has(toolCallId))
          this.currentToolCalls.set(toolCallId, "in_progress");
        const partial = ev.partialResult;
        if (this.bashToolCallIds.has(toolCallId)) {
          this.emitBashOutputUpdate({ toolCallId, status: "in_progress", result: partial });
          break;
        }
        const text = this.fileMutationToolCallIds.has(toolCallId) ? "" : toolResultToText(partial);
        this.emit({
          sessionUpdate: "tool_call_update",
          toolCallId,
          status: "in_progress",
          content: text ? [{ type: "content", content: { type: "text", text } }] : undefined,
          ...this.fileMutationToolCallIds.has(toolCallId) ? {} : { rawOutput: partial }
        });
        break;
      }
      case "tool_execution_end": {
        const toolCallId = String(ev.toolCallId ?? "");
        if (!toolCallId)
          break;
        const result = ev.result;
        const isError = Boolean(ev.isError);
        if (this.bashToolCallIds.has(toolCallId)) {
          this.emitBashOutputUpdate({
            toolCallId,
            status: isError ? "failed" : "completed",
            result,
            isError
          });
          this.cleanupToolCall(toolCallId);
          break;
        }
        const text = toolResultToText(result);
        const snapshot = this.fileSnapshots.get(toolCallId);
        let content;
        let hasStructuredDiff = false;
        if (!isError && snapshot) {
          try {
            const abs = isAbsolute(snapshot.path) ? snapshot.path : resolvePath(this.cwd, snapshot.path);
            const newText = readFileSync2(abs, "utf8");
            if (snapshot.oldText === null || newText !== snapshot.oldText) {
              hasStructuredDiff = true;
              content = [
                {
                  type: "diff",
                  path: snapshot.path,
                  oldText: snapshot.oldText,
                  newText
                }
              ];
            }
          } catch {}
        }
        if (!content && !hasStructuredDiff && text) {
          content = [{ type: "content", content: { type: "text", text } }];
        }
        this.emit({
          sessionUpdate: "tool_call_update",
          toolCallId,
          status: isError ? "failed" : "completed",
          content,
          ...hasStructuredDiff ? {} : { rawOutput: result }
        });
        this.cleanupToolCall(toolCallId);
        break;
      }
      case "extension_error": {
        const source = stringProp(ev, "extensionPath") ?? "unknown";
        const error = stringProp(ev, "error") ?? "unknown error";
        const text = ev.event === "command" ? `/${source.replace(/^command:/, "")} failed: ${error}` : ev.event === "skill_expansion" ? `Skill "${source}" could not be loaded: ${error}` : `Extension "${source}" error: ${error}`;
        this.emit({
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: `

${text}

` },
          _meta: { piAcp: { notify: { level: "error" } } }
        });
        break;
      }
      case "extension_ui_request": {
        this.handleExtensionUiRequest(ev).catch(() => {
          const id = stringProp(ev, "id");
          if (!id) {
            return;
          }
          this.proc.sendExtensionUiResponse({ id, cancelled: true }).catch(() => {});
        });
        break;
      }
      case "auto_retry_start": {
        this.emit({
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: formatAutoRetryMessage(ev) }
        });
        break;
      }
      case "auto_retry_end": {
        if (ev.success === false) {
          if (this.pendingTurn) {
            const reason = stringProp(ev, "finalError")?.trim();
            const error = toPromptError(reason || this.pendingTurn.error);
            const attempt = ev.attempt;
            this.pendingTurn.error = typeof attempt === "number" && Number.isSafeInteger(attempt) && attempt > 0 ? new RequestError(error.code, `${error.message} (after ${attempt} ${attempt === 1 ? "retry" : "retries"})`, error.data) : error;
          }
          break;
        }
        if (ev.success !== true)
          break;
        this.emit({
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: "Retry finished, resuming." }
        });
        break;
      }
      case "compaction_start":
      case "auto_compaction_start": {
        if (ev.reason === "manual")
          break;
        this.emit({
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text: "Context nearing limit, running automatic compaction..."
          }
        });
        break;
      }
      case "compaction_end":
      case "auto_compaction_end": {
        this.usageVersion++;
        if (ev.reason === "manual")
          break;
        if (ev.aborted === true) {
          if (this.pendingTurn)
            this.pendingTurn.error = toPromptError("Compaction was cancelled.");
          break;
        }
        if (typeof ev.errorMessage === "string" || ev.result === null) {
          if (this.pendingTurn)
            this.pendingTurn.error = toPromptError(ev.errorMessage);
          break;
        }
        if (!ev.result)
          break;
        this.emit({
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text: "Automatic compaction finished; context was summarized to continue the session."
          }
        });
        break;
      }
      case "agent_start": {
        if (this.pendingTurn && !this.pendingTurn.piSettled)
          this.pendingTurn.modelStarted = true;
        else {
          this.untrackedRun = true;
          if (!this.pendingTurn)
            this.cancelRequested = false;
        }
        break;
      }
      case "turn_end": {
        break;
      }
      case "agent_end": {
        break;
      }
      case "agent_settled": {
        this.failUnfinishedToolCalls();
        if (this.untrackedRun) {
          this.untrackedRun = false;
          if (!this.pendingTurn)
            this.startNextQueuedTurn();
        } else if (this.pendingTurn) {
          this.pendingTurn.piSettled = true;
          this.settleTurnGuarded(this.pendingTurn);
        }
        break;
      }
      default:
        break;
    }
  }
  async withToolCallsHeldForDialog(run) {
    this.openExtensionDialogs++;
    for (const toolCallId of this.toolCallsAwaitingOutput) {
      if (this.currentToolCalls.get(toolCallId) !== "in_progress")
        continue;
      this.toolCallsHeldByDialog.add(toolCallId);
      this.setToolCallStatus(toolCallId, "pending");
    }
    let approved = false;
    try {
      approved = await run();
    } finally {
      this.openExtensionDialogs--;
      if (approved && this.openExtensionDialogs === 0) {
        for (const toolCallId of this.toolCallsHeldByDialog) {
          if (this.currentToolCalls.get(toolCallId) === "pending")
            this.setToolCallStatus(toolCallId, "in_progress");
        }
      }
      if (this.openExtensionDialogs === 0)
        this.toolCallsHeldByDialog.clear();
    }
  }
  setToolCallStatus(toolCallId, status) {
    this.currentToolCalls.set(toolCallId, status);
    this.emit({ sessionUpdate: "tool_call_update", toolCallId, status });
  }
  async handleExtensionUiRequest(ev) {
    const id = stringProp(ev, "id");
    const method = stringProp(ev, "method");
    if (!id) {
      return;
    }
    if ((method === "select" || method === "confirm") && !this.announced) {
      await this.announcedSignal.promise;
      if (this.disposed || this.terminalError)
        return;
    }
    if (method === "select") {
      await this.withToolCallsHeldForDialog(() => this.handleExtensionSelect(ev, id));
      return;
    }
    if (method === "confirm") {
      await this.withToolCallsHeldForDialog(() => this.handleExtensionConfirm(ev, id));
      return;
    }
    if (method === "input" || method === "editor") {
      this.emit({
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: `Pi ${method} UI request is not supported in ACP yet; cancelling it.`
        }
      });
      await this.proc.sendExtensionUiResponse({ id, cancelled: true });
      return;
    }
    if (method === "notify") {
      this.emit({
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: stringProp(ev, "message") ?? "Pi notification" },
        _meta: { piAcp: { notify: { level: stringProp(ev, "notifyType") ?? "info" } } }
      });
      await this.proc.sendExtensionUiResponse({ id, cancelled: true });
      return;
    }
    await this.proc.sendExtensionUiResponse({ id, cancelled: true });
  }
  async handleExtensionSelect(ev, id) {
    const rawOptions = ev.options;
    const options = Array.isArray(rawOptions) ? rawOptions.map((option) => String(option)) : [];
    if (!options.length) {
      await this.proc.sendExtensionUiResponse({ id, cancelled: true });
      return false;
    }
    const permissionOptions = options.map((name, index2) => ({
      optionId: `${CHOICE_OPTION_PREFIX}${index2}`,
      name,
      kind: toPermissionOptionKind(name)
    }));
    const selected = await this.requestExtensionPermission(id, ev, permissionOptions);
    if (selected === null) {
      return false;
    }
    const selectedOptionId = selected.outcome.outcome === "selected" ? selected.outcome.optionId : null;
    const index = selectedOptionId === null ? null : optionIndex(selectedOptionId);
    const value = index === null ? null : options.at(index) ?? null;
    await this.proc.sendExtensionUiResponse(value === null ? { id, cancelled: true } : { id, value });
    return index !== null && permissionOptions[index]?.kind === "allow_once";
  }
  async handleExtensionConfirm(ev, id) {
    const selected = await this.requestExtensionPermission(id, ev, CONFIRM_PERMISSION_OPTIONS);
    if (selected === null) {
      return false;
    }
    if (selected.outcome.outcome === "cancelled") {
      await this.proc.sendExtensionUiResponse({ id, cancelled: true });
      return false;
    }
    const confirmed = selected.outcome.optionId === "yes";
    await this.proc.sendExtensionUiResponse({ id, confirmed });
    return confirmed;
  }
  async requestExtensionPermission(id, ev, options) {
    await this.flushEmits();
    try {
      return await this.conn.requestPermission({
        sessionId: this.sessionId,
        toolCall: extensionUiToolCall(id, ev),
        options
      });
    } catch {
      await this.proc.sendExtensionUiResponse({ id, cancelled: true });
      return null;
    }
  }
};
function extensionUiToolCall(id, ev) {
  const method = stringProp(ev, "method") ?? "ui";
  const title = stringProp(ev, "title") ?? `Pi ${method}`;
  const rawInput = { method };
  for (const key of EXTENSION_UI_RAW_INPUT_KEYS) {
    if (Object.hasOwn(ev, key))
      rawInput[key] = ev[key];
  }
  return {
    toolCallId: `pi-ui-${id}`,
    title,
    kind: "other",
    status: "pending",
    rawInput
  };
}
function stringProp(source, key) {
  const value = source[key];
  return typeof value === "string" ? value : null;
}
function optionIndex(optionId) {
  if (!optionId.startsWith(CHOICE_OPTION_PREFIX)) {
    return null;
  }
  const rawIndex = optionId.slice(CHOICE_OPTION_PREFIX.length);
  if (!rawIndex) {
    return null;
  }
  const index = Number(rawIndex);
  return Number.isSafeInteger(index) && index >= 0 && String(index) === rawIndex ? index : null;
}
function formatAutoRetryMessage(ev) {
  const attempt = Number(ev.attempt);
  const maxAttempts = Number(ev.maxAttempts);
  const delayMs = Number(ev.delayMs);
  const reason = stringProp(ev, "errorMessage")?.trim();
  const suffix = reason ? ` ${reason}` : "";
  if (!Number.isFinite(attempt) || !Number.isFinite(maxAttempts) || !Number.isFinite(delayMs)) {
    return `Retrying...${suffix}`;
  }
  let delaySeconds = Math.round(delayMs / 1000);
  if (delayMs > 0 && delaySeconds === 0)
    delaySeconds = 1;
  return `Retrying (attempt ${attempt}/${maxAttempts}, waiting ${delaySeconds}s)...${suffix}`;
}
function toToolKind(toolName) {
  switch (toolName) {
    case "read":
      return "read";
    case "write":
    case "edit":
      return "edit";
    case "bash":
      return "execute";
    default:
      return "other";
  }
}
function promptToSessionTitle(blocks) {
  const normalized = blocks.filter((block) => block.type === "text").map((block) => block.text).join(" ").replace(/\s+/gu, " ").trim();
  if (!normalized)
    return null;
  return Array.from(normalized).slice(0, 80).join("");
}
function promptToPiMessage(blocks) {
  let message = "";
  const images = [];
  for (const b of blocks) {
    switch (b.type) {
      case "text":
        message += b.text;
        break;
      case "resource_link":
        message += `
[Context] ${b.uri}`;
        break;
      case "image": {
        images.push({
          type: "image",
          mimeType: b.mimeType,
          data: b.data
        });
        break;
      }
      case "resource": {
        const r = b.resource;
        const uri = typeof r?.uri === "string" ? r.uri : "(unknown)";
        if (typeof r?.text === "string") {
          const mime = typeof r?.mimeType === "string" ? r.mimeType : "text/plain";
          message += `
[Embedded Context] ${uri} (${mime})
${r.text}`;
        } else if (typeof r?.blob === "string") {
          const mime = typeof r?.mimeType === "string" ? r.mimeType : "application/octet-stream";
          const bytes = Buffer.byteLength(r.blob, "base64");
          message += `
[Embedded Context] ${uri} (${mime}, ${bytes} bytes)`;
        } else {
          message += `
[Embedded Context] ${uri}`;
        }
        break;
      }
      case "audio": {
        const bytes = Buffer.byteLength(b.data, "base64");
        message += `
[Audio] (${b.mimeType}, ${bytes} bytes) not supported by pi-acp`;
        break;
      }
      default:
        break;
    }
  }
  return { message, images };
}
function isObject2(x) {
  return Boolean(x) && typeof x === "object" && !Array.isArray(x);
}
function deepMerge(a, b) {
  const out = { ...a };
  for (const [k, v] of Object.entries(b)) {
    const av = out[k];
    if (isObject2(av) && isObject2(v))
      out[k] = deepMerge(av, v);
    else
      out[k] = v;
  }
  return out;
}
function readJsonFile(path) {
  try {
    if (!existsSync(path))
      return {};
    const raw = readFileSync3(path, "utf-8");
    const data = JSON.parse(raw);
    return isObject2(data) ? data : {};
  } catch {
    return {};
  }
}
function getMergedSettings(cwd) {
  const globalSettingsPath = join2(getAgentDir(), "settings.json");
  const projectSettingsPath = resolve(cwd, ".pi", "settings.json");
  const global2 = readJsonFile(globalSettingsPath);
  const project = readJsonFile(projectSettingsPath);
  return deepMerge(global2, project);
}
function expandHome(path) {
  if (path === "~")
    return homedir2();
  if (path.startsWith("~/") || process.platform === "win32" && path.startsWith("~\\")) {
    return join2(homedir2(), path.slice(2));
  }
  return path;
}
function getAgentDir() {
  const dir = process.env.PI_CODING_AGENT_DIR;
  return dir ? resolve(expandHome(dir)) : join2(homedir2(), ".pi", "agent");
}
function getEnableSkillCommands(cwd) {
  const merged = getMergedSettings(cwd);
  const direct = merged.enableSkillCommands;
  if (typeof direct === "boolean")
    return direct;
  const nested = isObject2(merged.skills) ? merged.skills.enableSkillCommands : undefined;
  if (typeof nested === "boolean")
    return nested;
  return true;
}
function getQuietStartup(cwd) {
  const merged = getMergedSettings(cwd);
  const direct = merged.quietStartup;
  if (typeof direct === "boolean")
    return direct;
  const legacy = merged.quietStart;
  if (typeof legacy === "boolean")
    return legacy;
  return false;
}
var DEFAULT_TAIL_BYTES = 262144;
var DEFAULT_HEAD_BYTES = 65536;
function readSessionDirFromSettings(agentDir) {
  const settingsPath = join3(agentDir, "settings.json");
  try {
    if (!existsSync2(settingsPath))
      return null;
    const raw = readFileSync4(settingsPath, "utf8");
    const data = JSON.parse(raw);
    if (!data || typeof data !== "object" || Array.isArray(data))
      return null;
    const sessionDir = data.sessionDir;
    if (typeof sessionDir !== "string" || !sessionDir.trim())
      return null;
    const dir = expandHome(sessionDir);
    return isAbsolute2(dir) ? dir : resolve2(agentDir, dir);
  } catch {
    return null;
  }
}
function getPiSessionsDir() {
  const agentDir = getAgentDir();
  return readSessionDirFromSettings(agentDir) ?? join3(agentDir, "sessions");
}
function walkJsonlFiles(dir, out) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true, encoding: "utf8" });
  } catch {
    return;
  }
  for (const e of entries) {
    const name = typeof e.name === "string" ? e.name : String(e.name);
    const p = join3(dir, name);
    if (e.isDirectory())
      walkJsonlFiles(p, out);
    else if (e.isFile() && name.endsWith(".jsonl"))
      out.push(p);
  }
}
function readFirstLine(path) {
  const fd = openSync(path, "r");
  try {
    const buf = Buffer.alloc(DEFAULT_HEAD_BYTES);
    const n = readSync(fd, buf, 0, buf.length, 0);
    if (n <= 0)
      return null;
    const s = buf.subarray(0, n).toString("utf-8");
    const idx = s.indexOf(`
`);
    return idx === -1 ? s.trim() : s.slice(0, idx).trim();
  } finally {
    try {
      closeSync(fd);
    } catch {}
  }
}
function readTail(path, tailBytes = DEFAULT_TAIL_BYTES) {
  const st = statSync(path);
  const start = Math.max(0, st.size - tailBytes);
  const len = st.size - start;
  const fd = openSync(path, "r");
  try {
    const buf = Buffer.alloc(len);
    const n = readSync(fd, buf, 0, buf.length, start);
    return buf.subarray(0, n).toString("utf-8");
  } finally {
    try {
      closeSync(fd);
    } catch {}
  }
}
function parseSessionHeader(firstLine) {
  try {
    const obj = JSON.parse(firstLine);
    if (obj?.type !== "session")
      return null;
    const sessionId = typeof obj?.id === "string" ? obj.id : null;
    const cwd = typeof obj?.cwd === "string" ? obj.cwd : null;
    if (!sessionId || !cwd)
      return null;
    return { sessionId, cwd };
  } catch {
    return null;
  }
}
function parseSessionInfoName(line) {
  if (!line.includes('"session_info"'))
    return null;
  try {
    const obj = JSON.parse(line.trim());
    return obj?.type === "session_info" && typeof obj?.name === "string" ? obj.name.trim() : null;
  } catch {
    return null;
  }
}
function pickTitleFromTail(tail) {
  const lines = tail.split(/\r?\n/);
  for (let i = lines.length - 1;i >= 0; i--) {
    const name = parseSessionInfoName(lines[i]);
    if (name !== null)
      return name;
  }
  return null;
}
function scanLines(path, visit) {
  const fd = openSync(path, "r");
  try {
    const buf = Buffer.alloc(DEFAULT_HEAD_BYTES);
    const decoder = new StringDecoder2("utf8");
    let leftover = "";
    let offset = 0;
    while (true) {
      const n = readSync(fd, buf, 0, buf.length, offset);
      if (n <= 0)
        break;
      offset += n;
      const lines = (leftover + decoder.write(buf.subarray(0, n))).split(/\r?\n/);
      leftover = lines.pop() ?? "";
      for (const line of lines)
        if (visit(line))
          return;
    }
    visit(leftover + decoder.end());
  } finally {
    try {
      closeSync(fd);
    } catch {}
  }
}
function scanSessionInfoNameFromFile(path) {
  let lastName = null;
  scanLines(path, (line) => {
    lastName = parseSessionInfoName(line) ?? lastName;
    return false;
  });
  return lastName;
}
function pickUpdatedAtFromTail(tail) {
  const lines = tail.split(/\r?\n/);
  for (let i = lines.length - 1;i >= 0; i--) {
    const line = lines[i].trim();
    if (!line)
      continue;
    try {
      const obj = JSON.parse(line);
      if (obj?.type !== "message")
        continue;
      const ts = typeof obj?.timestamp === "string" ? obj.timestamp : null;
      if (!ts)
        continue;
      const d = new Date(ts);
      if (Number.isFinite(d.getTime()))
        return d.toISOString();
    } catch {}
  }
  for (let i = lines.length - 1;i >= 0; i--) {
    const line = lines[i].trim();
    if (!line)
      continue;
    try {
      const obj = JSON.parse(line);
      const ts = typeof obj?.timestamp === "string" ? obj.timestamp : null;
      if (!ts)
        continue;
      const d = new Date(ts);
      if (Number.isFinite(d.getTime()))
        return d.toISOString();
    } catch {}
  }
  return null;
}
function titleFromUserMessage(line) {
  try {
    const obj = JSON.parse(line.trim());
    if (obj?.type !== "message" || obj?.message?.role !== "user")
      return null;
    const content = obj?.message?.content;
    if (typeof content === "string")
      return promptToSessionTitle([{ type: "text", text: content }]);
    if (!Array.isArray(content))
      return null;
    return promptToSessionTitle(content.filter((block) => typeof block === "object" && block !== null && ("type" in block) && block.type === "text" && ("text" in block) && typeof block.text === "string"));
  } catch {
    return null;
  }
}
function pickFallbackTitleFromHead(path) {
  let title = null;
  let count = 0;
  scanLines(path, (line) => {
    if (!line.trim())
      return false;
    if (++count > 2000)
      return true;
    title = titleFromUserMessage(line) || null;
    return title !== null;
  });
  return title;
}
function readTitle(path, tail) {
  const name = pickTitleFromTail(tail) ?? scanSessionInfoNameFromFile(path);
  return name || pickFallbackTitleFromHead(path);
}
function readPiSessionTitle(path) {
  try {
    return readTitle(path, readTail(path));
  } catch {
    return null;
  }
}
function readSessionListItem(file, st, previous) {
  let header;
  try {
    const first = readFirstLine(file);
    header = first ? parseSessionHeader(first) : null;
  } catch {
    return;
  }
  if (!header)
    return { item: null, complete: true };
  const item = {
    sessionId: header.sessionId,
    cwd: header.cwd,
    title: null,
    updatedAt: st.mtime.toISOString(),
    sessionFile: file
  };
  try {
    const tail = readTail(file);
    item.updatedAt = pickUpdatedAtFromTail(tail) ?? item.updatedAt;
    item.title = readTitle(file, tail);
    return { item, complete: true };
  } catch {
    return { item: { ...item, title: previous?.title ?? null }, complete: false };
  }
}
var listCache = /* @__PURE__ */ new Map;
function isUnchanged(cached, st) {
  return cached.ino === st.ino && cached.mtimeMs === st.mtimeMs && cached.ctimeMs === st.ctimeMs && cached.size === st.size;
}
function listPiSessions() {
  const sessionsDir = getPiSessionsDir();
  const files = [];
  walkJsonlFiles(sessionsDir, files);
  const nextCache = /* @__PURE__ */ new Map;
  const items = [];
  for (const file of files) {
    let st;
    try {
      st = statSync(file);
    } catch {
      continue;
    }
    const hit = listCache.get(file);
    if (hit && isUnchanged(hit, st)) {
      nextCache.set(file, hit);
      if (hit.item)
        items.push(hit.item);
      continue;
    }
    const read = readSessionListItem(file, st, hit?.item);
    if (!read)
      continue;
    if (read.complete) {
      nextCache.set(file, { ino: st.ino, mtimeMs: st.mtimeMs, ctimeMs: st.ctimeMs, size: st.size, item: read.item });
    } else if (hit) {
      nextCache.set(file, hit);
    }
    if (read.item)
      items.push(read.item);
  }
  listCache = nextCache;
  items.sort((a, b) => {
    const aa = a.updatedAt ?? "";
    const bb = b.updatedAt ?? "";
    return bb.localeCompare(aa);
  });
  return items;
}
function findPiSession(sessionId) {
  const all = listPiSessions();
  return all.find((s) => s.sessionId === sessionId) ?? null;
}
function parseCommandArgs(argsString) {
  const args = [];
  let current = "";
  let inQuote = null;
  for (let i = 0;i < argsString.length; i++) {
    const ch = argsString[i];
    if (inQuote) {
      if (ch === inQuote)
        inQuote = null;
      else
        current += ch;
      continue;
    }
    if (ch === '"' || ch === "'") {
      inQuote = ch;
    } else if (ch === " " || ch === "\t") {
      if (current) {
        args.push(current);
        current = "";
      }
    } else {
      current += ch;
    }
  }
  if (current)
    args.push(current);
  return args;
}
function parsePiCommands(data) {
  const commands = data?.commands;
  if (!Array.isArray(commands))
    return [];
  const out = [];
  for (const c of commands) {
    const name = typeof c?.name === "string" ? c.name.trim() : "";
    if (!name)
      continue;
    const source = typeof c?.source === "string" ? c.source : "";
    const sourceInfo = c?.sourceInfo;
    const path = typeof sourceInfo?.path === "string" && !/^(builtin:|<)/.test(sourceInfo.path) ? sourceInfo.path : undefined;
    out.push({
      name,
      description: typeof c?.description === "string" ? c.description.trim() : "",
      source,
      ...path ? { path } : {}
    });
  }
  return out;
}
function toAvailableCommands(commands, opts) {
  return commands.filter((c) => opts.enableSkillCommands || c.source !== "skill").map((c) => ({
    name: c.name,
    description: c.description || `(${c.source || "command"})`,
    input: { hint: "optional arguments" }
  }));
}
function maybeAuthRequiredError(err) {
  const msg = String(err?.message ?? err ?? "");
  const s = msg.toLowerCase();
  const patterns = [
    "api key",
    "apikey",
    "missing key",
    "no key",
    "not configured",
    "unauthorized",
    "authentication",
    "permission denied",
    "forbidden",
    "401",
    "403"
  ];
  const hit = patterns.some((p) => s.includes(p));
  if (!hit)
    return null;
  return RequestError.authRequired({
    authMethods: getAuthMethods()
  }, "Configure an API key or log in with an OAuth provider.");
}
var MODEL_CONFIG_ID = "model";
var THOUGHT_LEVEL_CONFIG_ID = "thought_level";
function commandText(message) {
  const trimmed = message.trimStart();
  return trimmed.startsWith("/") ? trimmed : message;
}
function builtinAvailableCommands() {
  return [
    {
      name: "compact",
      description: "Manually compact the session context",
      input: { hint: "optional custom instructions" }
    },
    {
      name: "autocompact",
      description: "Toggle automatic context compaction",
      input: { hint: "on|off|toggle" }
    },
    {
      name: "export",
      description: "Export session to an HTML file in the session cwd"
    },
    {
      name: "session",
      description: "Show session stats (messages, tokens, cost, session file)"
    },
    {
      name: "name",
      description: "Set session display name",
      input: { hint: "<name>" }
    },
    {
      name: "steering",
      description: "Get/set pi steering message delivery mode (how queued steering messages are delivered)",
      input: { hint: "(no args to show) all | one-at-a-time" }
    },
    {
      name: "follow-up",
      description: "Get/set pi follow-up message delivery mode (how queued follow-up messages are delivered)",
      input: { hint: "(no args to show) all | one-at-a-time" }
    },
    {
      name: "changelog",
      description: "Show pi changelog"
    }
  ];
}
var PI_COMMANDS_TIMEOUT_MS = 5000;
async function listPiCommands(proc) {
  try {
    return parsePiCommands(await proc.getCommands(PI_COMMANDS_TIMEOUT_MS));
  } catch {
    return null;
  }
}
function mergeCommands(a, b) {
  const out = [];
  const seen = /* @__PURE__ */ new Set;
  for (const c of [...a, ...b]) {
    if (seen.has(c.name))
      continue;
    seen.add(c.name);
    out.push(c);
  }
  return out;
}
var pkg = readNearestPackageJson(import.meta.url);
var PiAcpAgent = class {
  conn;
  sessions = new SessionManager;
  store = new SessionStore;
  restoringSessions = /* @__PURE__ */ new Map;
  dispose() {
    this.sessions.disposeAll();
  }
  lastSessionCwd = null;
  constructor(conn, _config) {
    this.conn = conn;
  }
  cleanupFailedNewSession(sessionId, state) {
    this.sessions.close(sessionId);
    const sessionFile = typeof state?.sessionFile === "string" && state.sessionFile.trim() ? state.sessionFile : this.store.get(sessionId)?.sessionFile;
    if (typeof sessionFile === "string" && sessionFile.trim()) {
      try {
        if (existsSync3(sessionFile))
          unlinkSync(sessionFile);
      } catch {}
    }
    this.store.delete(sessionId);
  }
  findStoredSession(sessionId) {
    const stored = this.store.get(sessionId);
    if (stored?.cwd && stored?.sessionFile) {
      return { cwd: stored.cwd, sessionFile: stored.sessionFile };
    }
    const piSession = findPiSession(sessionId);
    if (!piSession)
      return null;
    this.store.upsert({
      sessionId,
      cwd: piSession.cwd,
      sessionFile: piSession.sessionFile
    });
    return {
      cwd: piSession.cwd,
      sessionFile: piSession.sessionFile
    };
  }
  canRestart(sessionId) {
    const stored = this.findStoredSession(sessionId);
    return stored !== null && existsSync3(stored.sessionFile);
  }
  closeIfCurrent(session) {
    if (this.sessions.maybeGet(session.sessionId) === session)
      this.sessions.close(session.sessionId);
    else
      session.dispose();
  }
  async restoreSession(sessionId, opts) {
    const existing = this.sessions.maybeGet(sessionId);
    if (existing && !(existing.isClosed && this.canRestart(sessionId)))
      return existing;
    if (existing) {
      this.sessions.close(sessionId);
      opts ??= { cwd: existing.cwd, mcpServers: existing.mcpServers };
    }
    const inFlight = this.restoringSessions.get(sessionId);
    if (inFlight)
      return inFlight;
    const restorePromise = (async () => {
      const stored = this.findStoredSession(sessionId);
      if (!stored) {
        throw RequestError.invalidParams(`Unknown sessionId: ${sessionId}`);
      }
      const cwd = opts?.cwd ?? stored.cwd;
      let proc;
      try {
        proc = await PiRpcProcess.spawn({
          cwd,
          sessionPath: stored.sessionFile,
          piCommand: process.env.PI_ACP_PI_COMMAND
        });
      } catch (e) {
        if (e?.name === "PiRpcSpawnError") {
          throw RequestError.internalError({ code: e?.code }, String(e?.message ?? e));
        }
        throw e;
      }
      const session = this.sessions.getOrCreate(sessionId, {
        cwd,
        mcpServers: opts?.mcpServers ?? [],
        conn: this.conn,
        proc
      });
      if (opts?.announce !== false)
        session.announce();
      this.lastSessionCwd = cwd;
      this.store.upsert({ sessionId, cwd, sessionFile: stored.sessionFile });
      const title = readPiSessionTitle(stored.sessionFile);
      if (title)
        await session.publishTitle(title, null);
      return session;
    })();
    this.restoringSessions.set(sessionId, restorePromise);
    try {
      return await restorePromise;
    } finally {
      this.restoringSessions.delete(sessionId);
    }
  }
  async initialize(params) {
    const supportedVersion = 1;
    const requested = params.protocolVersion;
    return {
      protocolVersion: requested === supportedVersion ? requested : supportedVersion,
      agentInfo: {
        name: pkg.name ?? "pi-acp",
        title: "pi ACP adapter",
        version: pkg.version ?? "0.0.0"
      },
      authMethods: getAuthMethods({
        supportsTerminalAuthMeta: params?.clientCapabilities?._meta?.["terminal-auth"] === true
      }),
      _meta: { steering: { supported: true } },
      agentCapabilities: {
        loadSession: true,
        mcpCapabilities: { http: false, sse: false },
        promptCapabilities: {
          image: true,
          audio: false,
          embeddedContext: process.env.PI_ACP_ENABLE_EMBEDDED_CONTEXT === "true"
        },
        sessionCapabilities: {
          list: {},
          close: {},
          delete: {}
        }
      }
    };
  }
  async newSession(params) {
    if (!isAbsolute3(params.cwd)) {
      throw RequestError.invalidParams(`cwd must be an absolute path: ${params.cwd}`);
    }
    this.lastSessionCwd = params.cwd;
    const enableSkillCommands = getEnableSkillCommands(params.cwd);
    const session = await this.sessions.create({
      cwd: params.cwd,
      mcpServers: params.mcpServers,
      conn: this.conn,
      piCommand: process.env.PI_ACP_PI_COMMAND
    });
    let state = null;
    let availableModels = null;
    let stateErr = null;
    let availableModelsErr = null;
    const piCommandsPromise = listPiCommands(session.proc);
    await Promise.all([
      piCommandsPromise,
      session.proc.getState().then((s) => {
        state = s;
      }).catch((err) => {
        stateErr = err;
        state = null;
      }),
      session.proc.getAvailableModels().then((m) => {
        availableModels = m;
      }).catch((err) => {
        availableModelsErr = err;
        availableModels = null;
      })
    ]);
    const availableModelsAuthErr = maybeAuthRequiredError(availableModelsErr);
    if (availableModelsAuthErr) {
      this.cleanupFailedNewSession(session.sessionId, state);
      throw availableModelsAuthErr;
    }
    if (availableModelsErr) {
      this.cleanupFailedNewSession(session.sessionId, state);
      throw RequestError.internalError({}, String(availableModelsErr?.message ?? availableModelsErr));
    }
    const rawModelsCount = Array.isArray(availableModels?.models) ? availableModels.models.length : 0;
    if (rawModelsCount === 0) {
      this.cleanupFailedNewSession(session.sessionId, state);
      throw RequestError.authRequired({ authMethods: getAuthMethods() }, "Configure an API key or log in with an OAuth provider.");
    }
    if (stateErr && maybeAuthRequiredError(stateErr)) {
      this.cleanupFailedNewSession(session.sessionId, state);
      throw RequestError.authRequired({ authMethods: getAuthMethods() }, "Configure an API key or log in with an OAuth provider.");
    }
    let configuration;
    try {
      if (stateErr)
        throw stateErr;
      configuration = await getSessionConfiguration(session.proc, { state, availableModels });
    } catch (err) {
      this.cleanupFailedNewSession(session.sessionId, state);
      throw maybeAuthRequiredError(err) ?? RequestError.internalError({}, String(err?.message ?? err));
    }
    const { configOptions, models, modes } = configuration;
    const piCommands = await piCommandsPromise;
    const quietStartup = getQuietStartup(params.cwd);
    const checkForUpdates = isUpdateCheckEnabled();
    const piVersion = !quietStartup || checkForUpdates ? getInstalledPiVersion() : null;
    const updateNotice = checkForUpdates && piVersion ? buildUpdateNotice(piVersion) : null;
    const preludeText = quietStartup ? updateNotice ? updateNotice + `
` : "" : buildStartupInfo({
      cwd: params.cwd,
      piCommands,
      piVersion,
      updateNotice
    });
    if (preludeText)
      session.setStartupInfo(preludeText);
    const response = {
      sessionId: session.sessionId,
      configOptions,
      models,
      modes,
      _meta: {
        piAcp: {
          startupInfo: preludeText || null
        }
      }
    };
    setTimeout(() => session.announce(), 0);
    setTimeout(() => {
      (async () => {
        await session.publishContextUsage();
        await this.publishAvailableCommands(session.sessionId, piCommands, enableSkillCommands);
      })();
    }, 0);
    return response;
  }
  async publishAvailableCommands(sessionId, piCommands, enableSkillCommands) {
    await this.conn.sessionUpdate({
      sessionId,
      update: {
        sessionUpdate: "available_commands_update",
        availableCommands: mergeCommands(builtinAvailableCommands(), toAvailableCommands(piCommands ?? [], { enableSkillCommands }))
      }
    }).catch(() => {});
  }
  async authenticate(_params) {
    return;
  }
  async extMethod(method, params) {
    if (method === "_session/steering") {
      return this.steering(params);
    }
    throw RequestError.methodNotFound(method);
  }
  async steering(params) {
    const sessionId = params.sessionId;
    if (typeof sessionId !== "string" || !Array.isArray(params.prompt)) {
      throw RequestError.invalidParams("sessionId and prompt are required");
    }
    const prompt = params.prompt;
    const session = await this.restoreSession(sessionId);
    if (session.isRunning) {
      const { message, images } = promptToPiMessage(prompt);
      try {
        await session.steer(commandText(message), images);
        return { outcome: "injected" };
      } catch {
        return { outcome: "failed" };
      }
    }
    const meta = params._meta;
    if (meta?.steering?.idleBehavior === "promptRequired") {
      return { outcome: "promptRequired", reason: "noRunningTurn" };
    }
    if (session.isClosed)
      return { outcome: "failed" };
    this.runPrompt({ sessionId, prompt }).catch((error) => this.conn.sessionUpdate({
      sessionId,
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: `Error: ${toPromptError(error).message}` }
      }
    }).catch(() => {}));
    return { outcome: "startedNewTurn", detached: true };
  }
  async prompt(params) {
    try {
      return await this.runPrompt(params);
    } catch (error) {
      throw toPromptError(error);
    }
  }
  async runPrompt(params) {
    const session = await this.restoreSession(params.sessionId);
    const { message, images } = promptToPiMessage(params.prompt);
    if (images.length === 0 && message.trimStart().startsWith("/")) {
      const trimmed = message.trim();
      const space = trimmed.indexOf(" ");
      const cmd = space === -1 ? trimmed.slice(1) : trimmed.slice(1, space);
      const argsString = space === -1 ? "" : trimmed.slice(space + 1);
      const args = parseCommandArgs(argsString);
      if (cmd === "compact") {
        const customInstructions = args.join(" ").trim() || undefined;
        const res = await session.proc.compact(customInstructions);
        const r = res && typeof res === "object" ? res : null;
        const tokensBefore = typeof r?.tokensBefore === "number" ? r.tokensBefore : null;
        const summary = typeof r?.summary === "string" ? r.summary : null;
        const headerLines = [
          `Compaction completed.${customInstructions ? " (custom instructions applied)" : ""}`,
          tokensBefore !== null ? `Tokens before: ${tokensBefore}` : null
        ].filter(Boolean);
        const text = headerLines.join(`
`) + (summary ? `

${summary}` : "");
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "session") {
        const stats = await session.proc.getSessionStats();
        const lines = [];
        if (stats?.sessionId)
          lines.push(`Session: ${stats.sessionId}`);
        if (stats?.sessionFile)
          lines.push(`Session file: ${stats.sessionFile}`);
        if (typeof stats?.totalMessages === "number")
          lines.push(`Messages: ${stats.totalMessages}`);
        if (typeof stats?.cost === "number")
          lines.push(`Cost: ${stats.cost}`);
        const t = stats?.tokens;
        if (t && typeof t === "object") {
          const parts = [];
          if (typeof t.input === "number")
            parts.push(`in ${t.input}`);
          if (typeof t.output === "number")
            parts.push(`out ${t.output}`);
          if (typeof t.cacheRead === "number")
            parts.push(`cache read ${t.cacheRead}`);
          if (typeof t.cacheWrite === "number")
            parts.push(`cache write ${t.cacheWrite}`);
          if (typeof t.total === "number")
            parts.push(`total ${t.total}`);
          if (parts.length)
            lines.push(`Tokens: ${parts.join(", ")}`);
        }
        const text = lines.length ? lines.join(`
`) : `Session stats:
${JSON.stringify(stats, null, 2)}`;
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "name") {
        const name = args.join(" ").trim();
        if (!name) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: { type: "text", text: "Usage: /name <name>" }
            }
          });
          return { stopReason: "end_turn" };
        }
        try {
          await session.setSessionName(name);
        } catch (e) {
          const msg = String(e?.message ?? e);
          const hint = /set_session_name/i.test(msg) ? " This requires a newer pi version that supports `set_session_name` in RPC mode." : "";
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: { type: "text", text: `Failed to set session name: ${msg}${hint}` }
            }
          });
          return { stopReason: "end_turn" };
        }
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text: `Session name set: ${name}` }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "steering") {
        const modeRaw = String(args[0] ?? "").toLowerCase();
        const state = await session.proc.getState();
        const current = String(state?.steeringMode ?? "");
        if (!modeRaw) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: `Steering mode: ${current || "unknown"}`
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        if (modeRaw !== "all" && modeRaw !== "one-at-a-time") {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: "Usage: /steering all | /steering one-at-a-time"
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        await session.proc.setSteeringMode(modeRaw);
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text: `Steering mode set to: ${modeRaw}` }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "follow-up") {
        const modeRaw = String(args[0] ?? "").toLowerCase();
        const state = await session.proc.getState();
        const current = String(state?.followUpMode ?? "");
        if (!modeRaw) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: `Follow-up mode: ${current || "unknown"}`
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        if (modeRaw !== "all" && modeRaw !== "one-at-a-time") {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: "Usage: /follow-up all | /follow-up one-at-a-time"
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        await session.proc.setFollowUpMode(modeRaw);
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text: `Follow-up mode set to: ${modeRaw}` }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "changelog") {
        const findChangelog = () => {
          try {
            const whichCmd = process.platform === "win32" ? "where" : "which";
            const which = spawnSync(whichCmd, ["pi"], { encoding: "utf-8" });
            const piPath = String(which.stdout ?? "").split(/\r?\n/)[0]?.trim();
            if (piPath) {
              const resolved = realpathSync(piPath);
              const pkgRoot = dirname2(dirname2(resolved));
              const p = join4(pkgRoot, "CHANGELOG.md");
              if (existsSync3(p))
                return p;
            }
          } catch {}
          try {
            const npmRoot = spawnSync("npm", ["root", "-g"], { encoding: "utf-8" });
            const root = String(npmRoot.stdout ?? "").trim();
            if (root) {
              const p = join4(root, "@earendil-works", "pi-coding-agent", "CHANGELOG.md");
              if (existsSync3(p))
                return p;
            }
          } catch {}
          return null;
        };
        const changelogPath = findChangelog();
        if (!changelogPath) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: { type: "text", text: "Changelog not found (couldn't locate pi installation)." }
            }
          });
          return { stopReason: "end_turn" };
        }
        let text = "";
        try {
          text = readFileSync5(changelogPath, "utf-8");
        } catch (e) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: { type: "text", text: `Failed to read changelog: ${String(e?.message ?? e)}` }
            }
          });
          return { stopReason: "end_turn" };
        }
        const maxChars = 20000;
        if (text.length > maxChars)
          text = text.slice(0, maxChars) + `

...(truncated)...`;
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "export") {
        const state = await session.proc.getState();
        const sessionFile = typeof state?.sessionFile === "string" ? state.sessionFile : null;
        const messageCount = typeof state?.messageCount === "number" ? state.messageCount : 0;
        if (!sessionFile || messageCount === 0 || !existsSync3(sessionFile)) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: "Nothing to export yet (no session messages). Send a prompt first."
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        try {
          const raw = readFileSync5(sessionFile, "utf-8");
          if (raw.trim().length === 0) {
            await this.conn.sessionUpdate({
              sessionId: session.sessionId,
              update: {
                sessionUpdate: "agent_message_chunk",
                content: {
                  type: "text",
                  text: "Nothing to export yet (empty session file). Send a prompt first."
                }
              }
            });
            return { stopReason: "end_turn" };
          }
        } catch {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: "Couldn't read session file for export. Try sending a prompt first."
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        const safeSessionId = session.sessionId.replace(/[^a-zA-Z0-9_-]/g, "_");
        const outputPath = join4(session.cwd, `pi-session-${safeSessionId}.html`);
        let resultPath = "";
        try {
          const result = await session.proc.exportHtml(outputPath);
          resultPath = result.path;
        } catch (e) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: `Export failed: ${String(e?.message ?? e)}`
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        if (!resultPath) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: "Export failed: no output path returned by pi."
              }
            }
          });
          return { stopReason: "end_turn" };
        }
        const uri = `file://${resultPath}`;
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: {
              type: "text",
              text: "Session exported: "
            }
          }
        });
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: {
              type: "resource_link",
              name: `pi-session-${safeSessionId}.html`,
              uri,
              mimeType: "text/html",
              title: "Session exported"
            }
          }
        });
        return { stopReason: "end_turn" };
      }
      if (cmd === "autocompact") {
        const mode = (args[0] ?? "toggle").toLowerCase();
        let enabled = null;
        if (mode === "on" || mode === "true" || mode === "enable" || mode === "enabled")
          enabled = true;
        else if (mode === "off" || mode === "false" || mode === "disable" || mode === "disabled")
          enabled = false;
        if (enabled === null) {
          const state = await session.proc.getState();
          const current = Boolean(state?.autoCompactionEnabled);
          enabled = !current;
        }
        await session.proc.setAutoCompaction(enabled);
        await this.conn.sessionUpdate({
          sessionId: session.sessionId,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: {
              type: "text",
              text: `Auto-compaction ${enabled ? "enabled" : "disabled"}.`
            }
          }
        });
        return { stopReason: "end_turn" };
      }
    }
    return {
      stopReason: await session.prompt(commandText(message), images, promptToSessionTitle(params.prompt) ?? undefined)
    };
  }
  async closeSession(params) {
    this.sessions.close(params.sessionId);
    return {};
  }
  async cancel(params) {
    const session = this.sessions.maybeGet(params.sessionId);
    if (!session || session.isClosed)
      return;
    await session.cancel();
  }
  async listSessions(params) {
    const all = listPiSessions();
    const effectiveCwd = params.cwd ?? this.lastSessionCwd;
    const filtered = effectiveCwd ? all.filter((s) => s.cwd === effectiveCwd) : all;
    const offset = params.cursor ? Number.parseInt(params.cursor, 10) : 0;
    const start = Number.isFinite(offset) && offset > 0 ? offset : 0;
    const PAGE_SIZE = 50;
    const page = filtered.slice(start, start + PAGE_SIZE);
    const sessions = page.map((s) => ({
      sessionId: s.sessionId,
      cwd: s.cwd,
      title: s.title,
      updatedAt: s.updatedAt
    }));
    const nextCursor = start + PAGE_SIZE < filtered.length ? String(start + PAGE_SIZE) : null;
    return { sessions, nextCursor, _meta: {} };
  }
  async loadSession(params) {
    if (!isAbsolute3(params.cwd)) {
      throw RequestError.invalidParams(`cwd must be an absolute path: ${params.cwd}`);
    }
    this.sessions.close(params.sessionId);
    this.lastSessionCwd = params.cwd;
    const stored = this.findStoredSession(params.sessionId);
    if (!stored) {
      throw RequestError.invalidParams(`Unknown sessionId: ${params.sessionId}`);
    }
    const enableSkillCommands = getEnableSkillCommands(params.cwd);
    const session = await this.restoreSession(params.sessionId, {
      cwd: params.cwd,
      mcpServers: params.mcpServers,
      announce: false
    });
    const proc = session.proc;
    let configuration;
    try {
      configuration = await getSessionConfiguration(proc);
    } catch (err) {
      this.closeIfCurrent(session);
      throw err;
    }
    const { configOptions, models, modes } = configuration;
    try {
      this.store.upsert({
        sessionId: params.sessionId,
        cwd: params.cwd,
        sessionFile: stored.sessionFile
      });
      const data = await proc.getMessages();
      const messages = Array.isArray(data?.messages) ? data.messages : [];
      const toolInputs = /* @__PURE__ */ new Map;
      for (const m of messages) {
        const role = String(m?.role ?? "");
        if (role === "user") {
          const text = normalizePiMessageText(m?.content);
          if (text) {
            await this.conn.sessionUpdate({
              sessionId: session.sessionId,
              update: {
                sessionUpdate: "user_message_chunk",
                content: { type: "text", text }
              }
            });
          }
        }
        const customText = displayedCustomMessageText(m);
        if (customText) {
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: customText } }
          });
        }
        if (role === "assistant") {
          for (const block of Array.isArray(m?.content) ? m.content : []) {
            if (block?.type === "toolCall" && typeof block.id === "string") {
              toolInputs.set(block.id, block.arguments);
            }
          }
          const text = normalizePiAssistantText(m?.content);
          if (text) {
            await this.conn.sessionUpdate({
              sessionId: session.sessionId,
              update: {
                sessionUpdate: "agent_message_chunk",
                content: { type: "text", text }
              }
            });
          }
        }
        if (role === "toolResult") {
          const toolName = String(m?.toolName ?? "tool");
          const toolCallId = String(m?.toolCallId ?? crypto.randomUUID());
          const toolInput = toolInputs.get(toolCallId);
          const isError = Boolean(m?.isError);
          const isBash = isBashTool(toolName);
          if (isBash) {
            const text2 = bashResultText(m);
            await this.conn.sessionUpdate({
              sessionId: session.sessionId,
              update: {
                sessionUpdate: "tool_call",
                toolCallId,
                title: bashCommand(toolInput) ?? bashCommand(m) ?? toolName,
                kind: "execute",
                status: isError ? "failed" : "completed",
                rawInput: toolInput ?? null,
                content: bashTerminalContent(toolCallId),
                _meta: bashTerminalInfoMeta(toolCallId, params.cwd)
              }
            });
            await this.conn.sessionUpdate({
              sessionId: session.sessionId,
              update: {
                sessionUpdate: "tool_call_update",
                toolCallId,
                status: isError ? "failed" : "completed",
                _meta: {
                  ...text2 ? bashTerminalOutputMeta(toolCallId, text2) : {},
                  ...bashTerminalExitMeta(toolCallId, bashExitCode(m, isError))
                }
              }
            });
            continue;
          }
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "tool_call",
              toolCallId,
              title: toolName,
              kind: toToolKind(toolName),
              status: isError ? "failed" : "completed",
              locations: toToolCallLocations(toolName, toolInput, params.cwd),
              rawInput: toolInput ?? null,
              rawOutput: m
            }
          });
          const text = toolResultToText(m);
          await this.conn.sessionUpdate({
            sessionId: session.sessionId,
            update: {
              sessionUpdate: "tool_call_update",
              toolCallId,
              status: isError ? "failed" : "completed",
              content: text ? [{ type: "content", content: { type: "text", text } }] : null,
              rawOutput: m
            }
          });
        }
      }
      session.announce(messages);
    } catch (err) {
      this.closeIfCurrent(session);
      throw err;
    }
    const response = {
      configOptions,
      models,
      modes,
      _meta: {
        piAcp: {
          startupInfo: null
        }
      }
    };
    setTimeout(() => {
      (async () => {
        await session.publishContextUsage();
        await this.publishAvailableCommands(session.sessionId, await listPiCommands(proc), enableSkillCommands);
      })();
    }, 0);
    return response;
  }
  async deleteSession(params) {
    await this.restoringSessions.get(params.sessionId)?.catch(() => {});
    this.sessions.close(params.sessionId);
    const stored = this.store.get(params.sessionId);
    const piSession = findPiSession(params.sessionId);
    if (!stored && !piSession) {
      return {};
    }
    const sessionFile = stored?.sessionFile ?? piSession?.sessionFile;
    if (sessionFile) {
      try {
        if (existsSync3(sessionFile))
          unlinkSync(sessionFile);
      } catch {}
    }
    this.store.delete(params.sessionId);
    return {};
  }
  async unstable_setSessionModel(params) {
    const session = await this.restoreSession(params.sessionId);
    await setSessionModel(session.proc, params.modelId);
    await emitConfigOptionsUpdate(this.conn, session.sessionId, session.proc);
    await session.publishContextUsage();
  }
  async setSessionMode(params) {
    const session = await this.restoreSession(params.sessionId);
    const mode = params.modeId;
    if (typeof mode !== "string" || mode.length === 0) {
      throw RequestError.invalidParams("Expected nonempty string modeId");
    }
    await session.proc.setThinkingLevel(mode);
    await emitConfigOptionsUpdate(this.conn, session.sessionId, session.proc);
    return {};
  }
  async setSessionConfigOption(params) {
    const session = await this.restoreSession(params.sessionId);
    const configId = String(params.configId);
    let modelChanged = false;
    if (typeof params.value !== "string") {
      throw RequestError.invalidParams(`Expected string value for config option: ${configId}`);
    }
    if (configId === MODEL_CONFIG_ID) {
      await setSessionModel(session.proc, params.value);
      modelChanged = true;
    } else if (configId === THOUGHT_LEVEL_CONFIG_ID) {
      if (params.value.length === 0) {
        throw RequestError.invalidParams("Expected nonempty thinking level");
      }
      await session.proc.setThinkingLevel(params.value);
    } else {
      throw RequestError.invalidParams(`Unknown config option: ${configId}`);
    }
    const configOptions = await emitConfigOptionsUpdate(this.conn, session.sessionId, session.proc);
    if (modelChanged)
      await session.publishContextUsage();
    return { configOptions };
  }
};
async function getThinkingState(proc, pre) {
  const state = pre?.state ?? await proc.getState();
  const available = await proc.getAvailableThinkingLevels();
  const current = state && typeof state === "object" && "thinkingLevel" in state ? state.thinkingLevel : undefined;
  if (typeof current !== "string" || current.length === 0 || !available.includes(current)) {
    throw new Error("pi returned a thinking level absent from available levels");
  }
  return {
    currentModeId: current,
    availableModes: available.map((id) => ({
      id,
      name: `Thinking: ${id}`,
      description: null
    }))
  };
}
async function getSessionConfiguration(proc, pre) {
  const state = pre?.state ?? await proc.getState();
  const [models, modes] = await Promise.all([getModelState(proc, { ...pre, state }), getThinkingState(proc, { state })]);
  return {
    configOptions: buildConfigOptions({ models, modes }),
    models,
    modes
  };
}
function buildConfigOptions(state) {
  const configOptions = [
    {
      type: "select",
      id: THOUGHT_LEVEL_CONFIG_ID,
      category: "thought_level",
      name: "Thinking",
      description: "Set the reasoning effort for this session",
      currentValue: state.modes.currentModeId,
      options: state.modes.availableModes.map((mode) => ({
        value: mode.id,
        name: mode.name,
        description: mode.description ?? null
      }))
    }
  ];
  if (state.models?.availableModels.length) {
    configOptions.unshift({
      type: "select",
      id: MODEL_CONFIG_ID,
      category: "model",
      name: "Model",
      description: "Select the model for this session",
      currentValue: state.models.currentModelId,
      options: state.models.availableModels.map((model) => ({
        value: model.modelId,
        name: model.name,
        description: model.description ?? null
      }))
    });
  }
  return configOptions;
}
function advertisedModel(provider, id, rawName) {
  const name = String(rawName ?? "").trim() || id;
  return {
    modelId: `${provider}/${id}`,
    name: name === id ? `${id} (${provider})` : `${provider}/${name}`,
    description: null
  };
}
async function getModelState(proc, pre) {
  let availableModels = [];
  const data = pre?.availableModels ?? await (async () => {
    try {
      return await proc.getAvailableModels();
    } catch {
      return null;
    }
  })();
  const models = Array.isArray(data?.models) ? data.models : [];
  availableModels = models.map((m) => {
    const provider = String(m?.provider ?? "").trim();
    const id = String(m?.id ?? "").trim();
    if (!provider || !id)
      return null;
    return advertisedModel(provider, id, m?.name);
  }).filter(Boolean);
  let currentModelId = null;
  const state = pre?.state ?? await (async () => {
    try {
      return await proc.getState();
    } catch {
      return null;
    }
  })();
  const model = state?.model;
  if (model && typeof model === "object") {
    const provider = String(model.provider ?? "").trim();
    const id = String(model.id ?? "").trim();
    if (provider && id) {
      currentModelId = `${provider}/${id}`;
      if (!availableModels.some((m) => m.modelId === currentModelId)) {
        availableModels.push(advertisedModel(provider, id, model.name));
      }
    }
  }
  if (!availableModels.length && !currentModelId)
    return null;
  if (!currentModelId)
    currentModelId = availableModels[0]?.modelId ?? "default";
  return {
    availableModels,
    currentModelId: currentModelId ?? availableModels[0]?.modelId ?? "default"
  };
}
async function emitConfigOptionsUpdate(conn, sessionId, proc) {
  const { configOptions, modes } = await getSessionConfiguration(proc);
  await conn.sessionUpdate({
    sessionId,
    update: { sessionUpdate: "current_mode_update", currentModeId: modes.currentModeId }
  });
  await conn.sessionUpdate({
    sessionId,
    update: {
      sessionUpdate: "config_option_update",
      configOptions
    }
  });
  return configOptions;
}
async function setSessionModel(proc, requestedModelId) {
  const requested = requestedModelId.trim();
  const key = (v) => String(v ?? "").trim();
  const match = (models) => models.find((m) => m && `${key(m.provider)}/${key(m.id)}` === requested) ?? (requested.includes("/") ? undefined : models.find((m) => m && key(m.id) === requested)) ?? undefined;
  let catalogError;
  let found;
  try {
    const data = await proc.getAvailableModels();
    found = match(Array.isArray(data?.models) ? data.models : []);
  } catch (err) {
    catalogError = err;
  }
  if (!found) {
    const state = await proc.getState().catch(() => null);
    if (state?.model && typeof state.model === "object")
      found = match([state.model]);
  }
  if (found) {
    await proc.setModel(String(found.provider), String(found.id));
    return;
  }
  if (catalogError && !requested.includes("/"))
    throw catalogError;
  const separator = requested.indexOf("/");
  if (separator < 1 || separator === requested.length - 1) {
    throw RequestError.invalidParams(`Unknown modelId: ${requestedModelId}`);
  }
  await proc.setModel(requested.slice(0, separator), requested.slice(separator + 1));
}
function isSemver(v) {
  return /^\d+\.\d+\.\d+(?:[-+].+)?$/.test(v);
}
function compareSemver(a, b) {
  const pa = a.split(/[.-]/).slice(0, 3).map((n) => Number(n));
  const pb = b.split(/[.-]/).slice(0, 3).map((n) => Number(n));
  for (let i = 0;i < 3; i++) {
    const da = pa[i] ?? 0;
    const db = pb[i] ?? 0;
    if (da > db)
      return 1;
    if (da < db)
      return -1;
  }
  return 0;
}
var PI_VERSION_TIMEOUT_MS = 2000;
function isUpdateCheckEnabled(env = process.env) {
  if (env.PI_SKIP_VERSION_CHECK)
    return false;
  return !["1", "true", "yes"].includes(env.PI_OFFLINE?.toLowerCase() ?? "");
}
function getInstalledPiVersion() {
  const cmd = getPiCommand(process.env.PI_ACP_PI_COMMAND);
  const run = shouldUseShellForPiCommand(cmd) ? import_cross_spawn2.default.sync : spawnSync;
  try {
    const res = run(cmd, ["--version"], { encoding: "utf-8", timeout: PI_VERSION_TIMEOUT_MS });
    if (res.status !== 0)
      return null;
    const version = (String(res.stdout ?? "").trim() || String(res.stderr ?? "").trim()).replace(/^v/i, "");
    return version || null;
  } catch {
    return null;
  }
}
function buildUpdateNotice(installed) {
  try {
    if (!isSemver(installed))
      return null;
    const latestRes = spawnSync("npm", ["view", "@earendil-works/pi-coding-agent", "version"], {
      encoding: "utf-8",
      timeout: 800
    });
    const latest = String(latestRes.stdout ?? "").trim().replace(/^v/i, "");
    if (!latest || !isSemver(latest))
      return null;
    if (compareSemver(latest, installed) <= 0)
      return null;
    return `New version available: v${latest} (installed v${installed}). Run: \`npm i -g @earendil-works/pi-coding-agent\``;
  } catch {
    return null;
  }
}
function buildStartupInfo(opts) {
  const md = [];
  if (opts.piVersion) {
    md.push(`pi v${opts.piVersion}`);
    md.push("---");
    md.push("");
  }
  const addSection = (title, items) => {
    const cleaned = items.map((s) => s.trim()).filter(Boolean);
    if (!cleaned.length)
      return;
    md.push(`## ${title}`);
    for (const item of cleaned)
      md.push(`- ${item}`);
    md.push("");
  };
  const contextItems = [];
  const contextPath = join4(opts.cwd, "AGENTS.md");
  if (existsSync3(contextPath))
    contextItems.push(contextPath);
  addSection("Context", contextItems);
  const piCommands = opts.piCommands ?? [];
  addSection("Skills", piCommands.filter((c) => c.source === "skill").map((c) => c.path ?? c.name));
  addSection("Prompts", piCommands.filter((c) => c.source === "prompt").map((c) => `/${c.name}`));
  const extItems = [];
  const extDir = join4(getAgentDir(), "extensions");
  try {
    const exts = readdirSync2(extDir).filter((f) => f.endsWith(".ts") || f.endsWith(".js"));
    for (const f of exts)
      extItems.push(join4(extDir, f));
  } catch {}
  const settingsPaths = [join4(getAgentDir(), "settings.json"), join4(opts.cwd, ".pi", "settings.json")];
  for (const settingsPath of settingsPaths) {
    try {
      const settings = JSON.parse(readFileSync5(settingsPath, "utf-8"));
      const pkgs = Array.isArray(settings?.packages) ? settings.packages : [];
      for (const pkg2 of pkgs) {
        const s = String(pkg2);
        if (s.startsWith("npm:")) {
          extItems.push(`${s}
  - index.ts`);
        } else {
          extItems.push(s);
        }
      }
    } catch {}
  }
  addSection("Extensions", extItems);
  if (opts.updateNotice) {
    md.push("---");
    md.push(opts.updateNotice);
    md.push("");
  }
  return md.join(`
`).trim() + `
`;
}
function readNearestPackageJson(metaUrl) {
  try {
    let dir = dirname2(fileURLToPath(metaUrl));
    for (let i = 0;i < 6; i++) {
      const p = join4(dir, "package.json");
      if (existsSync3(p)) {
        const json = JSON.parse(readFileSync5(p, "utf-8"));
        return { name: json?.name, version: json?.version };
      }
      dir = dirname2(dir);
    }
  } catch {}
  return { name: "pi-acp", version: "0.0.0" };
}
if (process.argv.includes("--terminal-login")) {
  const { spawnSync: spawnSync2 } = await import("child_process");
  const cmd = getPiCommand(process.env.PI_ACP_PI_COMMAND);
  const res = spawnSync2(cmd, [], {
    stdio: "inherit",
    env: process.env,
    shell: shouldUseShellForPiCommand(cmd)
  });
  if (res.error && res.error.code === "ENOENT") {
    process.stderr.write(`pi-acp: could not start pi (command not found: ${cmd}). Install it via \`npm install -g @earendil-works/pi-coding-agent\` or ensure \`pi\` is on your PATH.
`);
    process.exit(1);
  }
  process.exit(typeof res.status === "number" ? res.status : 1);
}
var input = new WritableStream({
  write(chunk) {
    return new Promise((resolve3) => {
      if (process.stdout.destroyed || !process.stdout.writable)
        return resolve3();
      try {
        process.stdout.write(chunk, (err) => {
          resolve3();
        });
      } catch {
        resolve3();
      }
    });
  }
});
var output = new ReadableStream({
  start(controller) {
    process.stdin.on("data", (chunk) => controller.enqueue(new Uint8Array(chunk)));
    process.stdin.on("end", () => controller.close());
    process.stdin.on("error", (err) => controller.error(err));
  }
});
var stream2 = ndJsonStream(input, output);
var agent;
var connection = new AgentSideConnection((conn) => {
  agent = new PiAcpAgent(conn);
  return agent;
}, stream2);
function shutdown() {
  try {
    agent.dispose();
  } catch {}
  try {
    process.exit(0);
  } catch {}
}
connection.closed.then(shutdown);
process.stdin.on("end", shutdown);
process.stdin.on("close", shutdown);
process.stdin.resume();
process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);
process.stdout.on("error", shutdown);
