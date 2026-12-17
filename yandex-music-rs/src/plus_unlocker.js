/*
 * yandex-music-rs — PlusUnlocker
 *
 * Port of the YandexMusicMod (5.113.2) "plus-unlocker" feature to the native
 * Rust/WebView2 host. Every exported HTML page loads /yandexMusicMod/renderer.js
 * from <head>, so the fetch interceptor below is installed before the Next.js
 * bundle issues any API requests.
 *
 * Handlers:
 *   account/about            -> hasPlus = true
 *   editorial-promotion      -> promotions = []
 *   proxy/plus-red-alert     -> alerts = []
 *   get-file-info            -> ad track downloadInfo replaced with the real track stream
 *   api.music.yandex.net/*   -> ad coverUri/ogImage repaired from /tracks metadata
 *   donation                 -> donations = []
 *   concerts                 -> concerts = [] (only when the mod hid that menu item)
 *   rotor/session/           -> "Промокод Upgrade" promo tracks dropped from the session
 */
(function () {
  "use strict";

  if (window.__ymPlusUnlockerInstalled) return;
  window.__ymPlusUnlockerInstalled = true;

  const API_ORIGIN = "https://api.music.yandex.net";
  // HMAC key for signing /get-file-info requests. The Rust host (plus_unlocker_script)
  // substitutes the key placeholder at serve time with YM_HMAC_SECRET from the runtime
  // environment, or with the value baked in at build time via option_env!.
  // Without a key the unlocker still works; only the ad-track get-file-info bypass is off.
  const SECRET_KEY = "__YM_HMAC_SECRET__";
  const originalFetch = window.fetch.bind(window);

  // --- analytics suppression (same as the mod's features/utils/utils.js) ---
  try {
    navigator.sendBeacon = function () {
      return true;
    };
  } catch (_) {}

  (function () {
    const originalAppendChild = document.head.appendChild;
    document.head.appendChild = function (element) {
      if (element instanceof HTMLScriptElement) {
        const src = element.src || "";
        if (
          src.includes("https://yandex.ru/ads/system/adsdk.js") ||
          src.includes("https://mc.yandex.ru/metrika/tag.js")
        ) {
          console.log("Заблокирована попытка добавить Yandex скрипт:", src);
          return true;
        }
      }
      return originalAppendChild.call(this, element);
    };
  })();

  // --- Yandex API helpers (port of the mod's features/utils/api.ts) ---
  function getOAuthToken() {
    try {
      const raw = localStorage.oauth;
      if (!raw) return null;
      const parsed = JSON.parse(raw);
      if (!parsed || parsed.value === undefined || parsed.value === null) return null;
      return "OAuth " + parsed.value;
    } catch (_) {
      return null;
    }
  }

  function apiHeaders(includeAuth) {
    const headers = {
      "X-Yandex-Music-Client": "YandexMusicDesktopAppWindows/" + window.VERSION,
      "X-Yandex-Music-Frontend": "new",
      "X-Yandex-Music-Without-Invocation-Info": "1",
    };
    if (includeAuth) {
      const token = getOAuthToken();
      if (token) headers.Authorization = token;
    }
    return headers;
  }

  // HMAC-SHA256, base64 without trailing "=" (same quirky slice(0, -1) as the mod).
  async function getSign(secretKey, data) {
    const encoder = new TextEncoder();
    const key = await crypto.subtle.importKey(
      "raw",
      encoder.encode(secretKey),
      { name: "HMAC", hash: { name: "SHA-256" } },
      true,
      ["sign", "verify"],
    );
    const signature = await crypto.subtle.sign("HMAC", key, encoder.encode(data));
    return btoa(String.fromCharCode(...new Uint8Array(signature))).slice(0, -1);
  }

  // Uses the native fetch directly so it never re-enters the interceptor.
  async function rawApiGet(pathAndQuery, headers, signal) {
    const init = { headers };
    if (signal) init.signal = signal;
    const response = await originalFetch(API_ORIGIN + pathAndQuery, init);
    let data = null;
    try {
      data = await response.json();
    } catch (_) {}
    return { status: response.status, statusText: response.statusText, data };
  }

  async function getTrackUrl(trackId, quality) {
    try {
      if (!SECRET_KEY) {
        return { ok: false, error: "HMAC secret is not configured (set YM_HMAC_SECRET)" };
      }
      const ts = Math.floor(Date.now() / 1000);
      const codecs = ["flac", "aac", "he-aac", "mp3", "flac-mp4", "aac-mp4", "he-aac-mp4"];
      const transports = ["encraw", "raw"];
      const transportsStr = transports.join(",");
      const requestedQuality = quality;

      // Composite ids ("userId:trackId") use the numeric part; UUIDs stay as-is.
      const rawId = String(trackId);
      const isUUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(rawId);
      const baseTrackId = isUUID ? rawId : rawId.split(":")[0];

      const sign = await getSign(
        SECRET_KEY,
        `${ts}${baseTrackId}${requestedQuality}${codecs.join("")}${transports.join("")}`,
      );

      for (let i = 0; i < 10; i++) {
        const query =
          `/get-file-info?ts=${ts}&trackId=${baseTrackId}&quality=${requestedQuality}` +
          `&codecs=${encodeURIComponent(codecs.join(","))}` +
          `&transports=${encodeURIComponent(transportsStr)}` +
          `&sign=${encodeURIComponent(sign)}`;
        const response = await rawApiGet(query, apiHeaders(true));
        if (response.status !== 200) {
          return { ok: false, error: `HTTP ${response.status}: ${response.statusText}` };
        }
        const downloadInfo = response.data && response.data.downloadInfo;
        if (!downloadInfo) {
          return { ok: false, error: "No downloadInfo in response" };
        }
        const returnedId = String(downloadInfo.trackId || "");
        const returnedBaseId = isUUID ? returnedId : returnedId.split(":")[0];
        if (returnedBaseId !== baseTrackId) {
          console.warn("[downloader] Track id mismatch :", downloadInfo.trackId, trackId);
          await new Promise((resolve) => setTimeout(resolve, 150));
          continue;
        }
        return { ok: true, value: downloadInfo };
      }
      return { ok: false, error: "Failed to get track URL: too many requests" };
    } catch (error) {
      return { ok: false, error: `Failed to get track URL: ${error}` };
    }
  }

  async function getTracksInfo(trackIds, skipAuth) {
    try {
      const query = `/tracks?trackIds=${trackIds.join(",")}&removeDuplicates=false&withProgress=true`;
      const response = await rawApiGet(query, apiHeaders(!skipAuth));
      if (response.status !== 200) {
        return { ok: false, error: `HTTP ${response.status}: ${response.statusText}` };
      }
      if (!Array.isArray(response.data)) {
        return { ok: false, error: "Invalid response format: expected array" };
      }
      return { ok: true, value: response.data };
    } catch (error) {
      return { ok: false, error: `Failed to get tracks info: ${error}` };
    }
  }

  // --- response handler registry + fetch interceptor (mod's utils.js) ---
  const responseHandlers = [];

  function onYandexApiResponse(urlMatch, handler) {
    responseHandlers.push({ url: urlMatch, handler });
  }

  function extractUrl(input) {
    if (typeof input === "string") return input;
    if (input && typeof input.url === "string") return input.url;
    if (input && typeof input.href === "string") return input.href;
    return "";
  }

  const yandexApiFetch = async function (url, args) {
    const resource = args[0];
    const config = args[1];
    console.log(`[YandexApiFetch] new request: ${url}`);

    if (!responseHandlers.some((h) => url.includes(h.url))) {
      return originalFetch(resource, config);
    }

    const response = await originalFetch(resource, config);
    const clonedResponse = response.clone();
    let data;
    try {
      data = await clonedResponse.json();
    } catch (_) {
      return response;
    }

    let resp = data;
    for (let i = 0; i < responseHandlers.length; i++) {
      if (url.includes(responseHandlers[i].url)) {
        resp = await responseHandlers[i].handler({ url, data: resp });
      }
    }

    if (resp) {
      return new Response(JSON.stringify(resp));
    }
    return new Response(JSON.stringify(data));
  };

  let fetchInterceptorInstalled = false;

  function initFetchInterceptor() {
    if (fetchInterceptorInstalled) return;
    fetchInterceptorInstalled = true;
    window.fetch = function (...args) {
      const input = args[0];
      const url = extractUrl(input);

      // Don't let analytics / trigger polling pile up errors in the console.
      if (
        url &&
        (url.includes("log.strm.yandex.ru") ||
          url.includes("api.music.yandex.net/dynamic-pages/trigger/polling"))
      ) {
        return new Promise((resolve) => resolve(new Response()));
      }

      if (url && url.startsWith(API_ORIGIN)) return yandexApiFetch(url, args);

      try {
        return originalFetch(...args);
      } catch (_) {}
    };
  }

  // Small standalone toast (the mod uses sonner through its React UI).
  function showToast(message, description) {
    try {
      const el = document.createElement("div");
      el.setAttribute("data-ym-plus-toast", "");
      el.style.cssText =
        "position:fixed;right:16px;bottom:16px;z-index:2147483647;max-width:360px;" +
        "padding:12px 16px;border-radius:10px;background:#2a2a2e;color:#fff;" +
        "font:13px/18px system-ui,sans-serif;box-shadow:0 8px 24px rgba(0,0,0,.35);";
      const title = document.createElement("div");
      title.textContent = message;
      title.style.cssText = "font-weight:600;margin-bottom:4px;";
      const desc = document.createElement("div");
      desc.textContent = description;
      desc.style.cssText = "opacity:.8;";
      el.appendChild(title);
      el.appendChild(desc);
      const attach = () => (document.body || document.documentElement).appendChild(el);
      if (document.body) attach();
      else document.addEventListener("DOMContentLoaded", attach, { once: true });
      setTimeout(() => el.remove(), 15000);
    } catch (_) {}
  }

  // === plus-unlocker handlers (features/plus-unlocker/plus-unlocker.ts) ===

  // Replace hasPlus with true when Yandex reports the current user.
  onYandexApiResponse("api.music.yandex.net/account/about", async function (response) {
    const data = response.data;
    data.hasPlus = true;
    console.log("[PlusUnlocker] Change hasPlus value:", data);
    return data;
  });

  // Strip Yandex promo content from editorial picks.
  onYandexApiResponse("/editorial-promotion", async function (response) {
    console.log("[PlusUnlocker] Remove promotions:", response.data);
    return { promotions: [] };
  });

  // Plus red alert banners.
  onYandexApiResponse("/proxy/plus-red-alert/v1/alerts", async function (response) {
    console.log("[PlusUnlocker] Remove plus-red-alert:", response.data);
    return { alerts: [] };
  });

  // Ad tracks served through get-file-info get their real stream back.
  onYandexApiResponse("api.music.yandex.net/get-file-info", async function (response) {
    const url = response.url;
    const data = response.data;
    const trackId = new URLSearchParams(url).get("trackId");
    if (!trackId) return data;

    const downloadInfo = data && data.downloadInfo;
    if (downloadInfo && downloadInfo.trackId === trackId) {
      return data;
    }
    const quality = downloadInfo ? downloadInfo.quality : undefined;

    const trackData = await getTrackUrl(trackId, quality);
    if (!trackData.ok) {
      console.error("[PlusUnlocker] Error getting track url for ad bypass :", trackData.error);
      return data;
    }
    console.log(`[PlusUnlocker] Ad bypassed for track ${trackId}`, trackData.value);
    return { downloadInfo: trackData.value };
  });

  // Ad tracks get their coverUri/ogImage swapped for ad artwork; repair them.
  onYandexApiResponse("api.music.yandex.net", async function (response) {
    function walk(obj, cb, path) {
      if (obj && typeof obj === "object") {
        if (Array.isArray(obj)) {
          obj.forEach((item, idx) => walk(item, cb, [...path, idx]));
        } else {
          cb(obj, path);
          Object.values(obj).forEach((value) => walk(value, cb, path));
        }
      }
    }

    const source = response.data;
    const ids = [];
    walk(source, (node) => {
      if (
        node &&
        "id" in node &&
        "realId" in node &&
        "coverUri" in node &&
        "ogImage" in node &&
        node.type === "music"
      ) {
        ids.push(node.id);
      }
    }, []);

    if (ids.length === 0) return source;

    const trackMetaResponse = await getTracksInfo(ids, true);
    if (!trackMetaResponse.ok) {
      console.error("[PlusUnlocker] Error getting new images:", trackMetaResponse.error);
      return source;
    }

    const metaById = new Map(trackMetaResponse.value.map((m) => [m.id, m]));

    walk(source, (node) => {
      if (node && "id" in node && "realId" in node && "coverUri" in node && "ogImage" in node) {
        const meta = metaById.get(node.id);
        if (!meta) return;
        node.coverUri = meta.coverUri;
        node.ogImage = meta.ogImage;
      }
    }, []);

    console.log("[PlusUnlocker] Ads in image bypassed for tracks", ids, source);
    return source;
  });

  // Donation blocks.
  onYandexApiResponse("/donation", async function (response) {
    console.log("[PlusUnlocker] Remove donations", response);
    return { donations: [] };
  });

  // Concerts blocks when the "concerts" menu item is hidden in mod settings.
  onYandexApiResponse("/concerts", async function (response) {
    let hiddenMenuItems = [];
    try {
      if (
        window.yandexMusicMod &&
        typeof window.yandexMusicMod.getStorageValue === "function"
      ) {
        hiddenMenuItems =
          (await window.yandexMusicMod.getStorageValue("custom-themes/hideMenuItems")) || [];
      }
    } catch (_) {}

    if (hiddenMenuItems.includes("concerts")) {
      console.log("[PlusUnlocker] Remove concerts", response);
      return { concerts: [] };
    }
  });

  // Rotor sessions: drop "Промокод Upgrade" promo tracks.
  onYandexApiResponse("/rotor/session/", async function (response) {
    const url = response.url;
    const data = response.data;

    if (url.includes("feedback")) return data;
    if (!data || !Array.isArray(data.sequence)) return data;

    const tracks = data.sequence;
    const isAllAds =
      tracks.length > 0 &&
      tracks.every((trackInfo) => trackInfo.track && trackInfo.track.title === "Промокод Upgrade");

    data.sequence = tracks.filter(
      (trackInfo) => trackInfo.track && trackInfo.track.title !== "Промокод Upgrade",
    );
    console.log("[PlusUnlocker] Remove all ads from session:", data);

    if (isAllAds) {
      showToast("Моя Волна больше не работает", [
        "Яндекс выдал вашему аккаунту теневой бан. Вы все еще сможете слушать треки в плейлистах",
        "и через поиск, но для получения рекомендаций нужно будет создать новый аккаунт и перенести",
        "треки туда.",
      ].join(" "));
    }

    return data;
  });

  initFetchInterceptor();
})();
