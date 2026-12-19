/**
 * Sandbox bootstrap. Runs inside `<iframe sandbox="allow-scripts">`, where the
 * origin is opaque: no cookies, no storage, no network (`default-src 'none'`).
 *
 * It validates the parent's run message, starts the script Worker from the
 * generated blob source, and kills the Worker when a run overstays its budget
 * (`worker.terminate()`), because a pure `while (true)` cannot be interrupted
 * from inside.
 *
 * Plain classic script on purpose: module scripts are CORS-fetched and an
 * opaque origin sends `Origin: null`, which the static server will not answer.
 */
(function () {
  "use strict";

  var PROTOCOL = 1;
  var MAX_SOURCE = 256 * 1024;
  var MAX_CANDLES = 20000;
  var GRACE_MS = 500;

  // The CSP header plus the opaque origin is the boundary (30.12); the name
  // shadowing inside the runtime is only a friendly error. Prove the header is
  // there before any script runs, and refuse every run when it is not.
  var CSP_MISSING = "sandbox csp missing";
  var csp = "checking";

  var worker = null;
  var busy = false;
  var currentId = 0;
  var timer = 0;

  function send(message) {
    parent.postMessage(message, "*");
  }

  function reply(id, result, error) {
    send({ type: "result", id: id, result: result, error: error });
  }

  function hostError(id, message) {
    reply(id, undefined, { kind: "host", message: message });
  }

  function runProblem(message) {
    if (!message || typeof message !== "object" || message.type !== "run") return "expected a run message";
    if (typeof message.id !== "number" || !isFinite(message.id)) return "id must be a number";
    if (typeof message.source !== "string" || !message.source) return "source must be a string";
    if (message.source.length > MAX_SOURCE) return "source is too large";
    if (!Array.isArray(message.candles)) return "candles must be an array";
    if (message.candles.length > MAX_CANDLES) return "too many candles";
    for (var i = 0; i < message.candles.length; i++) {
      var bar = message.candles[i];
      if (!bar || typeof bar.time !== "number" || typeof bar.close !== "number") {
        return "candle " + i + " is invalid";
      }
    }
    return "";
  }

  function spawn() {
    var code = self.__OC_SDK_WORKER__;
    if (typeof code !== "string" || !code) return;
    var blob = new Blob([code], { type: "text/javascript" });
    worker = new Worker(URL.createObjectURL(blob));
    worker.onmessage = function (event) {
      var data = event.data;
      if (!busy || !data || data.type !== "result" || data.id !== currentId) return;
      complete(data.result, data.error);
    };
    worker.onerror = function (event) {
      if (!busy) return;
      complete(undefined, { kind: "runtime", message: "worker error: " + (event.message || "unknown") });
    };
  }

  function complete(result, error) {
    var id = currentId;
    clearTimeout(timer);
    timer = 0;
    busy = false;
    currentId = 0;
    reply(id, result, error);
  }

  /** A refused probe is the evidence we want; only success or an open socket flips it. */
  function probe(run) {
    return new Promise(function (resolve) {
      var settled = false;
      function done(refused) {
        if (settled) return;
        settled = true;
        resolve(refused);
      }
      run(done);
      setTimeout(function () {
        // No evidence either way: keep the friendly-error path, not a silent bypass.
        done(true);
      }, 1500);
    });
  }

  function probeFetch() {
    return probe(function (done) {
      try {
        // `no-cors` so the answer is about the CSP, not about CORS: the request
        // is cross-origin (the document's origin is opaque), and a missing
        // `Access-Control-Allow-Origin` would otherwise look like a refusal.
        fetch(location.href, { mode: "no-cors" }).then(
          function () {
            done(false);
          },
          function () {
            done(true);
          },
        );
      } catch (error) {
        void error;
        done(true);
      }
    });
  }

  function probeSocket() {
    return probe(function (done) {
      var url = String(location.href).replace(/^http/, "ws");
      try {
        var socket = new WebSocket(url);
        socket.onopen = function () {
          done(false);
          try {
            socket.close();
          } catch (error) {
            void error;
          }
        };
        socket.onerror = function () {
          done(true);
        };
      } catch (error) {
        void error;
        done(true);
      }
    });
  }

  function selfTest() {
    return Promise.all([probeFetch(), probeSocket()]).then(function (results) {
      csp = results[0] && results[1] ? "ok" : "missing";
      if (csp === "missing") {
        send({ type: "ready", protocol: PROTOCOL, csp: "missing" });
        return;
      }
      spawn();
      send({ type: "ready", protocol: PROTOCOL });
    });
  }

  function dispatch(message) {
    busy = true;
    currentId = message.id;
    var limits = message.options && message.options.limits;
    var budget = (limits && typeof limits.runMs === "number" && limits.runMs) || 1000;
    timer = setTimeout(function () {
      timer = 0;
      var id = currentId;
      busy = false;
      currentId = 0;
      try {
        worker.terminate();
      } catch (error) {
        void error;
      }
      worker = null;
      spawn();
      reply(id, undefined, { kind: "limit", message: "script exceeded its time budget" });
    }, budget + GRACE_MS);
    worker.postMessage(message);
  }

  self.addEventListener("message", function (event) {
    if (event.source !== parent) return;
    var message = event.data;
    var problem = runProblem(message);
    if (problem) {
      hostError(message && typeof message.id === "number" ? message.id : 0, problem);
      return;
    }
    if (csp !== "ok") {
      hostError(message.id, csp === "missing" ? CSP_MISSING : "the sandbox is starting");
      return;
    }
    if (busy) {
      hostError(message.id, "the sandbox is busy");
      return;
    }
    if (!worker) spawn();
    if (!worker) {
      hostError(message.id, "the sandbox worker is not loaded");
      return;
    }
    dispatch(message);
  });

  selfTest();
})();
