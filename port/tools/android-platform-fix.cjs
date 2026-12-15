/**
 * RSCode Android extension host preload (modeled on VSCodroid's platform-fix.js).
 *
 * Keeps `process.platform === 'android'` globally so Android-aware packages work,
 * while fixing Python/Jupyter extensions that check `os.platform()` or `/^linux/`
 * and otherwise fall through to `OSType.Unknown` on Android.
 */
'use strict';

if (process.platform === 'android') {
  const Module = require('module');
  const realLoad = Module._load;
  const JUPYTER_BUNDLE = /[\\/]ms-toolsai\.jupyter-[^\\/]+[\\/]dist[\\/]extension\.node\.js$/;
  const PYTHON_BUNDLE = /[\\/]ms-python\.python-[^\\/]+[\\/]out[\\/]client[\\/]extension\.js$/;
  let linuxOs = null;

  Module._load = function (request, parent) {
    if (
      (request === 'os' || request === 'node:os') &&
      parent &&
      (JUPYTER_BUNDLE.test(parent.filename || '') || PYTHON_BUNDLE.test(parent.filename || ''))
    ) {
      if (!linuxOs) {
        linuxOs = Object.assign({}, realLoad.apply(this, arguments), {
          platform() {
            return 'linux';
          },
        });
      }
      return linuxOs;
    }
    return realLoad.apply(this, arguments);
  };

  const PYTHON_PLATFORM_TEST =
    /\/\^linux\/\.test\(([\w$]+(?:\.[\w$]+)*)\)\s*\?\s*([\w$]+(?:\.[\w$]+)*)\.Linux\s*:\s*\2\.Unknown/g;
  const realCompile = Module.prototype._compile;

  Module.prototype._compile = function (content, filename) {
    if (typeof filename === 'string' && PYTHON_BUNDLE.test(filename) && typeof content === 'string') {
      const rewritten = content.replace(
        PYTHON_PLATFORM_TEST,
        (_m, arg, enumRef) => `/^linux|^android/.test(${arg})?${enumRef}.Linux:${enumRef}.Unknown`
      );
      const args = Array.prototype.slice.call(arguments);
      args[0] = rewritten;
      return realCompile.apply(this, args);
    }
    return realCompile.apply(this, arguments);
  };
}
