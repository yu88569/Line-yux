import { assertEquals, assertExists } from "@std/assert";
import {
  createMessageView,
  FLEX_METADATA_VERSION,
  needsFlexMetadataRefresh,
} from "../src/message_view.ts";
import {
  cacheFlexImage,
  extractFlexImageUrls,
  flexImageCachePath,
  isAllowedFlexImageUrl,
} from "../src/flex_media.ts";
import { createMediaCache } from "../src/media_cache.ts";

// Minimal valid 1x1 PNG (> 32 bytes so existingFile/existingImage accept it).
const TINY_PNG = new Uint8Array([
  0x89,
  0x50,
  0x4e,
  0x47,
  0x0d,
  0x0a,
  0x1a,
  0x0a,
  0x00,
  0x00,
  0x00,
  0x0d,
  0x49,
  0x48,
  0x44,
  0x52,
  0x00,
  0x00,
  0x00,
  0x01,
  0x00,
  0x00,
  0x00,
  0x01,
  0x08,
  0x02,
  0x00,
  0x00,
  0x00,
  0x90,
  0x77,
  0x53,
  0xde,
  0x00,
  0x00,
  0x00,
  0x0c,
  0x49,
  0x44,
  0x41,
  0x54,
  0x08,
  0xd7,
  0x63,
  0xf8,
  0xcf,
  0xc0,
  0x00,
  0x00,
  0x03,
  0x01,
  0x01,
  0x00,
  0x18,
  0xdd,
  0x8d,
  0xb0,
  0x00,
  0x00,
  0x00,
  0x00,
  0x49,
  0x45,
  0x4e,
  0x44,
  0xae,
  0x42,
  0x60,
  0x82,
]);

// Minimal JPEG-magic payload (> 32 bytes so existingFile/existingImage accept it).
const TINY_JPEG = (() => {
  const bytes = new Uint8Array(64);
  bytes.set([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46]);
  bytes[62] = 0xff;
  bytes[63] = 0xd9;
  return bytes;
})();

const { extractFlex } = createMessageView({
  normType: (value) => String(value),
  existingFullImage: () => Promise.resolve(null),
  existingImage: () => Promise.resolve(null),
  mediaDest: (id) => id,
  thumbDest: (id) => id,
  isValidAudioFile: () => Promise.resolve(false),
  uiMediaPath: () => Promise.resolve(null),
  stickerDir: "",
});

Deno.test("Flex preserves nested layout and every appointment field", () => {
  const contents = {
    type: "bubble",
    header: {
      type: "box",
      layout: "vertical",
      backgroundColor: "#0c6b5c",
      contents: [{ type: "text", text: "แจ้งเตือนล่วงหน้า 1 วัน" }],
    },
    body: {
      type: "box",
      layout: "vertical",
      contents: Array.from(
        { length: 30 },
        (_, i) => ({ type: "text", text: `Appointment field ${i}` }),
      ),
    },
  };
  const result = extractFlex({ FLEX_JSON: JSON.stringify(contents) });
  assertEquals(result?.contents, contents);
  assertEquals(Array.isArray(result?.texts) && result.texts.length, 31);
  assertEquals(
    extractFlex({
      FLEX_JSON: JSON.stringify({
        type: "flex",
        contents,
        altText: "Schedule",
      }),
    })?.contents,
    contents,
  );
});

Deno.test("Flex message action sends text instead of the button label", () => {
  const result = extractFlex({
    FLEX_JSON: JSON.stringify({
      type: "bubble",
      body: {
        type: "box",
        contents: [{
          type: "button",
          action: {
            type: "message",
            label: "Details",
            text: "Show appointment",
          },
        }],
      },
    }),
  });
  assertEquals(result?.actions, [{
    kind: "message",
    label: "Details",
    data: "Show appointment",
    uri: null,
  }]);
});

Deno.test("Malformed Flex keeps alt text and old cached messages refresh once", () => {
  assertEquals(extractFlex({ FLEX_JSON: "{", ALT_TEXT: "Schedule" }), {
    altText: "Schedule",
    texts: [],
    actions: [],
    contents: null,
  });
  assertEquals(extractFlex({ FLEX_JSON: "{" }), null);
  assertEquals(
    needsFlexMetadataRefresh([{ contentType: "FLEX", flex: {} }]),
    true,
  );
  assertEquals(
    needsFlexMetadataRefresh([{
      contentType: "FLEX",
      flexMetadataVersion: FLEX_METADATA_VERSION,
    }]),
    false,
  );
  assertEquals(needsFlexMetadataRefresh([{ contentType: "NONE" }]), false);
});

Deno.test("isAllowedFlexImageUrl accepts HTTPS CDN URLs and rejects unsafe schemes or local/private hosts", () => {
  const allowed = [
    "https://scdn.line-apps.com/n/channel_devcenter/img/fx/01_1_cafe.png",
    "https://obs.line-scdn.net/0h123456789/f256x256",
    "https://bot.example.org/assets/icon.webp?v=2",
    "https://1.1.1.1/logo.png",
  ];
  for (const url of allowed) {
    assertEquals(isAllowedFlexImageUrl(url), true, `expected allowed: ${url}`);
  }

  const disallowed = [
    "",
    "not-a-url",
    "http://scdn.line-apps.com/hero.png",
    "file:///etc/passwd",
    "data:image/png;base64,iVBORw0KGgo=",
    "https://localhost/hero.png",
    "https://localhost./hero.png",
    "https://api.localhost/hero.png",
    "https://printer.local/hero.png",
    "https://metadata.google.internal/computeMetadata/v1/",
    "https://127.0.0.1/secret.png",
    "https://127.255.255.254/secret.png",
    "https://0.0.0.0/secret.png",
    "https://10.0.0.1/secret.png",
    "https://10.255.1.2/secret.png",
    "https://172.16.0.1/secret.png",
    "https://172.31.255.255/secret.png",
    "https://192.168.1.10/secret.png",
    "https://169.254.169.254/latest/meta-data/",
    "https://100.64.0.1/cgnat.png",
    "https://100.127.255.254/cgnat.png",
    "https://[::1]/secret.png",
    "https://[fe80::1]/secret.png",
    "https://2130706433/numeric.png",
    "https://0x7f000001/hex.png",
    "https://0177.0.0.1/octal.png",
    "https://127.1/short.png",
    "https://0x08080808/hex-public.png",
    "https://router/a.png",
    "https://metadata/computeMetadata/v1/",
    "https://cdn.example.com:8443/hero.png",
    "https://user:pass@cdn.example.com/hero.png",
    "https://0x08080808\\a.png",
    "https://\t0x08080808/a.png",
  ];
  for (const url of disallowed) {
    assertEquals(
      isAllowedFlexImageUrl(url),
      false,
      `expected rejected: ${url}`,
    );
  }
});

Deno.test("extractFlexImageUrls deduplicates allowed image and icon URLs across hero, body, and carousel", () => {
  const hero = "https://scdn.line-apps.com/hero.png";
  const star = "https://scdn.line-apps.com/star.png";
  const slide2 = "https://obs.line-scdn.net/slide2.jpg";

  const carousel = {
    type: "carousel",
    contents: [
      {
        type: "bubble",
        hero: { type: "image", url: hero },
        body: {
          type: "box",
          layout: "baseline",
          contents: [
            { type: "icon", url: star },
            { type: "icon", url: star },
            { type: "image", url: "http://insecure.example.com/no.png" },
            { type: "icon", url: "https://127.0.0.1/loopback.png" },
            { type: "image", url: "file:///tmp/local.png" },
            {
              type: "button",
              action: {
                type: "uri",
                label: "Open",
                uri: "https://example.com/not-an-image",
              },
            },
          ],
        },
      },
      {
        type: "bubble",
        hero: { type: "image", url: slide2 },
        footer: {
          type: "box",
          layout: "horizontal",
          contents: [
            { type: "image", url: hero },
            { type: "icon", url: "https://192.168.0.1/lan.png" },
          ],
        },
      },
    ],
  };

  assertEquals(extractFlexImageUrls(carousel), [hero, star, slide2]);
  assertEquals(extractFlexImageUrls(carousel, 2), [hero, star]);
});

Deno.test("cacheFlexImage downloads PNG and octet-stream JPEG, reuses cache, and enforces safety limits", async () => {
  const dir = await Deno.makeTempDir({ prefix: "line-gtk-flex-media-" });
  try {
    const cache = createMediaCache({
      getClient: () => null,
      avatarDir: dir,
      mediaDir: dir,
      thumbMax: 440,
      thumbBytes: 220_000,
      previewMaxEdge: 512,
      refetchMessageData: () => Promise.resolve(null),
    });
    const inFlight = new Map<string, Promise<string | null>>();

    const pngUrl = "https://cdn.example.com/hero.png";
    const jpgUrl = "https://cdn.example.com/photo.jpg";
    const htmlUrl = "https://cdn.example.com/page.html";
    const bigUrl = "https://cdn.example.com/huge.png";
    const redirectBlockedUrl = "https://cdn.example.com/redirect-ssrf.png";
    const redirectSafeUrl = "https://cdn.example.com/redirect-safe.png";
    const redirectTargetUrl = "https://img.example.com/final.png";
    const dnsPrivateUrl = "https://rebind-v4.example.com/a.png";
    const dnsPrivateV6Url = "https://rebind-v6.example.com/a.png";
    const dnsMappedV6Url = "https://rebind-mapped.example.com/a.png";
    const tinyTruncatedUrl = "https://cdn.example.com/truncated.png";

    const fetchedUrls: string[] = [];
    const fetchFn: typeof fetch = (input) => {
      const target = typeof input === "string"
        ? input
        : input instanceof URL
        ? input.href
        : input.url;
      fetchedUrls.push(target);

      if (target === pngUrl) {
        return Promise.resolve(
          new Response(TINY_PNG, {
            status: 200,
            headers: { "content-type": "image/png" },
          }),
        );
      }
      if (target === jpgUrl) {
        return Promise.resolve(
          new Response(TINY_JPEG, {
            status: 200,
            headers: { "content-type": "binary/octet-stream" },
          }),
        );
      }
      if (target === htmlUrl) {
        return Promise.resolve(
          new Response("<html><body>not an image</body></html>", {
            status: 200,
            headers: { "content-type": "text/html; charset=utf-8" },
          }),
        );
      }
      if (target === bigUrl) {
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(TINY_PNG);
            controller.enqueue(new Uint8Array(256));
            controller.close();
          },
        });
        return Promise.resolve(
          new Response(stream, {
            status: 200,
            headers: { "content-type": "image/png" },
          }),
        );
      }
      if (target === redirectBlockedUrl) {
        return Promise.resolve(
          new Response(null, {
            status: 302,
            headers: { location: "http://127.0.0.1/secret.png" },
          }),
        );
      }
      if (target === redirectSafeUrl) {
        return Promise.resolve(
          new Response(null, {
            status: 302,
            headers: { location: redirectTargetUrl },
          }),
        );
      }
      if (target === redirectTargetUrl) {
        return Promise.resolve(
          new Response(TINY_PNG, {
            status: 200,
            headers: { "content-type": "image/png" },
          }),
        );
      }
      if (target === tinyTruncatedUrl) {
        return Promise.resolve(
          new Response(TINY_PNG.slice(0, 16), {
            status: 200,
            headers: { "content-type": "image/png" },
          }),
        );
      }
      return Promise.resolve(new Response(null, { status: 404 }));
    };

    const resolveDns = (host: string, recordType: "A" | "AAAA") => {
      if (host === "rebind-v4.example.com" && recordType === "A") {
        return Promise.resolve(["127.0.0.1"]);
      }
      if (host === "rebind-v6.example.com" && recordType === "AAAA") {
        return Promise.resolve(["fe80::1"]);
      }
      if (host === "rebind-mapped.example.com" && recordType === "AAAA") {
        return Promise.resolve(["::ffff:127.0.0.1"]);
      }
      return Promise.resolve(recordType === "A" ? ["93.184.216.34"] : []);
    };

    const runtime = {
      existingImage: cache.existingImage,
      writeImageFile: cache.writeImageFile,
      fetchFn,
      resolveDns,
      inFlight,
    };

    // 1. Downloads valid PNG and reuses disk cache without refetching.
    const pngPath = await cacheFlexImage(pngUrl, dir, runtime);
    assertEquals(pngPath, await flexImageCachePath(dir, pngUrl));
    assertExists(pngPath);
    assertEquals(fetchedUrls.filter((u) => u === pngUrl).length, 1);

    const pngAgain = await cacheFlexImage(pngUrl, dir, runtime);
    assertEquals(pngAgain, pngPath);
    assertEquals(fetchedUrls.filter((u) => u === pngUrl).length, 1);

    // 2. Downloads valid JPEG served as binary/octet-stream.
    const jpgPath = await cacheFlexImage(jpgUrl, dir, runtime);
    assertEquals(jpgPath, await flexImageCachePath(dir, jpgUrl));

    // 3. Rejects non-image HTML response.
    const htmlPath = await cacheFlexImage(htmlUrl, dir, runtime);
    assertEquals(htmlPath, null);

    // 4. Rejects oversized streamed response exceeding maxBytes.
    const bigPath = await cacheFlexImage(bigUrl, dir, {
      ...runtime,
      maxBytes: 128,
    });
    assertEquals(bigPath, null);

    // 5. Blocks 302 redirect to http://127.0.0.1/secret.png without fetching it.
    const blockedPath = await cacheFlexImage(redirectBlockedUrl, dir, runtime);
    assertEquals(blockedPath, null);
    assertEquals(
      fetchedUrls.includes("http://127.0.0.1/secret.png"),
      false,
    );

    // 6. Allows safe HTTPS redirect to another allowed host.
    const safeRedirectPath = await cacheFlexImage(
      redirectSafeUrl,
      dir,
      runtime,
    );
    assertEquals(
      safeRedirectPath,
      await flexImageCachePath(dir, redirectSafeUrl),
    );

    // 7. Blocks DNS-to-private IPv4, IPv6, and IPv4-mapped IPv6 before fetching.
    for (const blocked of [dnsPrivateUrl, dnsPrivateV6Url, dnsMappedV6Url]) {
      assertEquals(await cacheFlexImage(blocked, dir, runtime), null);
      assertEquals(fetchedUrls.includes(blocked), false);
    }

    // 8. Rejects truncated 16-byte PNG payloads (< 33 bytes).
    assertEquals(await cacheFlexImage(tinyTruncatedUrl, dir, runtime), null);
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});

Deno.test("forUiMessages populates flex.images from disk cache and tracks needsMedia", async () => {
  const dir = await Deno.makeTempDir({ prefix: "line-gtk-flex-ui-" });
  try {
    const cache = createMediaCache({
      getClient: () => null,
      avatarDir: dir,
      mediaDir: dir,
      thumbMax: 440,
      thumbBytes: 220_000,
      previewMaxEdge: 512,
      refetchMessageData: () => Promise.resolve(null),
    });

    const view = createMessageView({
      normType: (value) => String(value ?? "NONE").toUpperCase(),
      existingFullImage: cache.existingFullImage,
      existingImage: cache.existingImage,
      mediaDest: cache.mediaDest,
      thumbDest: cache.thumbDest,
      isValidAudioFile: () => Promise.resolve(false),
      uiMediaPath: () => Promise.resolve(null),
      stickerDir: dir,
      mediaDir: dir,
    });

    const heroUrl = "https://scdn.line-apps.com/n/channel_devcenter/hero.png";
    const iconUrl = "https://scdn.line-apps.com/n/channel_devcenter/icon.png";
    const flexMsg = {
      id: "flex-1",
      contentType: "FLEX",
      flex: {
        altText: "Promo",
        texts: ["Promo"],
        actions: [],
        contents: {
          type: "bubble",
          hero: { type: "image", url: heroUrl },
          body: {
            type: "box",
            layout: "baseline",
            contents: [{ type: "icon", url: iconUrl }],
          },
        },
      },
    };

    // Nothing cached yet -> flex.images is empty, needsMedia is true.
    const [uncached] = await view.forUiMessages([flexMsg]);
    assertEquals((uncached.flex as Record<string, unknown>).images, {});
    assertEquals(uncached.needsMedia, true);

    // Only hero cached -> flex.images has hero, needsMedia still true.
    const heroPath = await flexImageCachePath(dir, heroUrl);
    await cache.writeImageFile(heroPath, TINY_PNG);
    const [partial] = await view.forUiMessages([flexMsg]);
    assertEquals((partial.flex as Record<string, unknown>).images, {
      [heroUrl]: heroPath,
    });
    assertEquals(partial.needsMedia, true);

    // Both cached -> flex.images has both, needsMedia is false.
    const iconPath = await flexImageCachePath(dir, iconUrl);
    await cache.writeImageFile(iconPath, TINY_PNG);
    const [complete] = await view.forUiMessages([flexMsg]);
    assertEquals((complete.flex as Record<string, unknown>).images, {
      [heroUrl]: heroPath,
      [iconUrl]: iconPath,
    });
    assertEquals(complete.needsMedia, false);

    // Text-only Flex -> needsMedia is false.
    const [textOnly] = await view.forUiMessages([{
      id: "flex-2",
      contentType: "FLEX",
      flex: {
        altText: "Text only",
        texts: ["Hello"],
        actions: [],
        contents: {
          type: "bubble",
          body: {
            type: "box",
            layout: "vertical",
            contents: [{ type: "text", text: "Hello" }],
          },
        },
      },
    }]);
    assertEquals(textOnly.needsMedia, false);
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});
