(function () {
  "use strict";
  if (window.__ymPreloadInstalled) return;
  window.__ymPreloadInstalled = true;

  const CFG = __YM_CONFIG_JSON__;

  window.VERSION = String(CFG.version);
  window.BRANCH = String(CFG.branch);
  window.PLATFORM = String(CFG.platform);
  window.DEVICE_INFO = CFG.deviceInfo;
  window.DEVICE_HOSTNAME = String(CFG.deviceHostname);

  // Safe compatibility stubs (clean client, no mod bypasses)
  window.ALWAYS_SHOW_PLAYER_TIMESTAMPS = () => false;
  window.ALWAYS_WIDE_BAR = () => false;
  window.CHANGE_DISLIKE_BUTTON_POS = () => false;

  const listeners = new Map();
  const pendingInvokes = new Map();
  let nextInvokeId = 1;

  function toBase64(bytes) {
    let binary = "";
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }
    return btoa(binary);
  }

  function serializeArg(arg) {
    if (arg instanceof ArrayBuffer) {
      return { __ymBytesBase64: toBase64(new Uint8Array(arg)) };
    }
    if (ArrayBuffer.isView(arg)) {
      return { __ymBytesBase64: toBase64(new Uint8Array(arg.buffer, arg.byteOffset, arg.byteLength)) };
    }
    return arg;
  }

  function postIpc(payload) {
    const str = JSON.stringify(payload);
    if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {
      window.chrome.webview.postMessage(str);
    } else if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(str);
    }
  }

  window.__ymEmitDesktopEvent = function (name, ...args) {
    const set = listeners.get(name);
    if (!set) return;
    // Match Electron's ipcRenderer.on(name, (event, ...args) => ...) callback contract.
    const fakeEvent = {};
    for (const fn of Array.from(set)) {
      try {
        fn(fakeEvent, ...args);
      } catch (err) {
        console.error("[yandex-music-rs] desktopEvents listener error:", name, err);
      }
    }
  };

  window.__ymResolveInvoke = function (id, value) {
    const entry = pendingInvokes.get(id);
    if (!entry) return;
    pendingInvokes.delete(id);
    entry.resolve(value === null ? undefined : value);
  };

  window.desktopEvents = {
    send(name, ...args) {
      postIpc({ kind: "send", name, args: args.map(serializeArg) });
    },
    on(name, listener) {
      if (typeof listener !== "function") return;
      let set = listeners.get(name);
      if (!set) {
        set = new Set();
        listeners.set(name, set);
      }
      set.add(listener);
    },
    off(name, listener) {
      const set = listeners.get(name);
      if (set) set.delete(listener);
    },
    invoke(name, ...args) {
      return new Promise((resolve, reject) => {
        const id = nextInvokeId++;
        pendingInvokes.set(id, { resolve, reject });
        postIpc({ kind: "invoke", id, name, args: args.map(serializeArg) });
      });
    },
  };

  // Initial background color matching stored/system theme to avoid flash on load.
  window.addEventListener("DOMContentLoaded", () => {
    const host = window.location.hostname;
    if (host === "music-application.localhost" || host === "desktop") {
      let theme = null;
      try {
        const raw = window.localStorage.getItem("theme");
        if (raw) theme = JSON.parse(raw)?.value || null;
      } catch (_) {}
      if (theme !== "light" && theme !== "dark") {
        theme = window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
      }
      document.documentElement.style.backgroundColor = theme === "light" ? "#FFFFFF" : "#000000";
    }

    // Inject draggable top bar + close button on Yandex Passport / OAuth login pages.
    if (/^(passport|oauth|sso\.passport|sso)\.ya(ndex)?\.\w{2,3}$/.test(host)) {
      mountPassportTitleBar();
    }
  });

  function mountPassportTitleBar() {
    if (document.getElementById("ym-title-bar")) return;
    const style = document.createElement("style");
    style.textContent = `
      #ym-title-bar {
        display: flex;
        position: fixed;
        top: 0; left: 0; right: 0;
        z-index: 2147483647;
        height: 32px;
        align-items: center;
        justify-content: flex-end;
        user-select: none;
        -webkit-app-region: drag;
      }
      #ym-title-bar button {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 46px;
        height: 32px;
        margin: 0; padding: 0; border: 0; outline: 0;
        background: transparent;
        cursor: pointer;
        -webkit-app-region: no-drag;
      }
      #ym-min-button:hover { background-color: rgba(255,255,255,0.12); }
      #ym-close-button:hover { background-color: #f23f42; }
    `;
    document.head.appendChild(style);

    const bar = document.createElement("div");
    bar.id = "ym-title-bar";

    const minBtn = document.createElement("button");
    minBtn.id = "ym-min-button";
    minBtn.type = "button";
    minBtn.title = "Свернуть";
    minBtn.innerHTML = `<svg width="10" height="1" viewBox="0 0 10 1"><rect width="10" height="1" fill="#888"/></svg>`;
    minBtn.onclick = () => window.desktopEvents.send("WINDOW_MINIMIZE");

    const closeBtn = document.createElement("button");
    closeBtn.id = "ym-close-button";
    closeBtn.type = "button";
    closeBtn.title = "Закрыть";
    closeBtn.innerHTML = `<svg width="10" height="10" viewBox="0 0 10 10"><path d="M0.7 0L5 4.3L9.3 0L10 0.7L5.7 5L10 9.3L9.3 10L5 5.7L0.7 10L0 9.3L4.3 5L0 0.7Z" fill="#888"/></svg>`;
    closeBtn.onclick = () => window.desktopEvents.send("WINDOW_CLOSE");

    bar.appendChild(minBtn);
    bar.appendChild(closeBtn);
    document.body.appendChild(bar);
  }

  // Frameless window drag (-webkit-app-region: drag) & 5px edge resize handling.
  const RESIZE_BORDER = 5;
  const INTERACTIVE_TAGS = new Set(["BUTTON", "A", "INPUT", "TEXTAREA", "SELECT", "OPTION", "LABEL"]);

  function getResizeDirection(x, y) {
    const w = window.innerWidth;
    const h = window.innerHeight;
    const left = x <= RESIZE_BORDER;
    const right = x >= w - RESIZE_BORDER;
    const top = y <= RESIZE_BORDER;
    const bottom = y >= h - RESIZE_BORDER;

    if (top && left) return "NorthWest";
    if (top && right) return "NorthEast";
    if (bottom && left) return "SouthWest";
    if (bottom && right) return "SouthEast";
    if (top) return "North";
    if (bottom) return "South";
    if (left) return "West";
    if (right) return "East";
    return null;
  }

  function cursorForDir(dir) {
    switch (dir) {
      case "North":
      case "South":
        return "ns-resize";
      case "East":
      case "West":
        return "ew-resize";
      case "NorthWest":
      case "SouthEast":
        return "nwse-resize";
      case "NorthEast":
      case "SouthWest":
        return "nesw-resize";
      default:
        return "";
    }
  }

  function isInDragRegion(target) {
    let el = target;
    while (el && el !== document.documentElement) {
      if (el instanceof Element) {
        if (INTERACTIVE_TAGS.has(el.tagName)) return false;
        const role = el.getAttribute("role");
        if (role === "button" || role === "slider" || role === "menuitem" || role === "tab") return false;
        const region = getComputedStyle(el).webkitAppRegion || getComputedStyle(el).getPropertyValue("app-region");
        if (region === "no-drag") return false;
        if (region === "drag") return true;
      }
      el = el.parentElement;
    }
    return false;
  }

  window.addEventListener("mousemove", (e) => {
    const dir = getResizeDirection(e.clientX, e.clientY);
    const cur = cursorForDir(dir);
    if (document.documentElement.style.cursor !== cur) {
      document.documentElement.style.cursor = cur;
    }
  });

  window.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    const dir = getResizeDirection(e.clientX, e.clientY);
    if (dir) {
      e.preventDefault();
      postIpc({ kind: "window_resize", dir });
      return;
    }
    if (isInDragRegion(e.target)) {
      e.preventDefault();
      if (e.detail === 2) {
        window.desktopEvents.send("WINDOW_MAXIMIZE");
      } else if (e.detail === 1) {
        postIpc({ kind: "window_drag" });
      }
    }
  });

  window.addEventListener("keydown", (e) => {
    if ((e.ctrlKey && e.shiftKey && (e.key === "I" || e.key === "i")) || e.key === "F12") {
      e.preventDefault();
      postIpc({ kind: "toggle_devtools" });
    }
  });
})();
