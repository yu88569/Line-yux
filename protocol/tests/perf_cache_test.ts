import { assertEquals, assertExists } from "@std/assert";
import { join } from "@std/path";
import { createMediaCache } from "../src/media_cache.ts";
import { CachedFileStorage } from "../src/storage.ts";
import { mergeHistory } from "../src/history.ts";
import { createCommandService } from "../src/commands.ts";
import { policyFor } from "../src/cache_policy.ts";
import { NotesService } from "../src/notes.ts";
import { CHAT_CACHE_VERSION, type ChatCache } from "../src/chat_identity.ts";

// Minimal valid 1x1 PNG bytes (> 32 bytes so existingFile accepts it).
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

Deno.test("makeThumb reuses existing thumbnail when full image is older and larger", async () => {
  const dir = await Deno.makeTempDir({ prefix: "line-gtk-thumb-" });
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
    const fullPath = cache.fullDest("m1", "png");
    const thumbPath = cache.thumbDest("m1");
    const bigFull = new Uint8Array(TINY_PNG.length + 256);
    bigFull.set(TINY_PNG);
    await Deno.writeFile(fullPath, bigFull);
    // Ensure thumb is written strictly after full image (smaller size, newer mtime).
    const earlier = new Date(Date.now() - 5_000);
    await Deno.utime(fullPath, earlier, earlier);
    await Deno.writeFile(thumbPath, TINY_PNG);
    const beforeStat = await Deno.stat(thumbPath);

    const resolved = await cache.makeThumb(fullPath, "m1");
    assertEquals(resolved, thumbPath);
    const afterStat = await Deno.stat(thumbPath);
    assertEquals(afterStat.mtime?.getTime(), beforeStat.mtime?.getTime());
    assertEquals(afterStat.size, beforeStat.size);
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});

Deno.test("imageDimensions parses PNG header without spawning ffprobe", async () => {
  const dir = await Deno.makeTempDir({ prefix: "line-gtk-dims-" });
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
    const imgPath = join(dir, "sample.png");
    await Deno.writeFile(imgPath, TINY_PNG);
    const dims = await cache.imageDimensions(imgPath);
    assertEquals(dims, { w: 1, h: 1 });
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});

Deno.test("CachedFileStorage serves reads from memory and persists atomically on flush", async () => {
  const dir = await Deno.makeTempDir({ prefix: "line-gtk-storage-" });
  try {
    const filePath = join(dir, "linejs-storage.json");
    const storage = new CachedFileStorage(filePath, 10_000);
    await storage.set("reqseq", 42);
    await storage.set("key", "value");
    assertEquals(await storage.get("reqseq"), 42);
    assertEquals(await storage.get("key"), "value");
    await storage.flush();

    const reloaded = new CachedFileStorage(filePath, 10_000);
    assertEquals(await reloaded.get("reqseq"), 42);
    assertEquals(await reloaded.get("key"), "value");
    await reloaded.flush();
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});

Deno.test("mergeHistory preserves needsMedia=false when cached paths survive", () => {
  const merged = mergeHistory(
    [
      {
        id: "100",
        createdTime: 1000,
        contentType: "IMAGE",
        imagePath: "/tmp/100.thumb.jpg",
        needsMedia: false,
      },
    ],
    [
      {
        id: "100",
        createdTime: 1000,
        contentType: "IMAGE",
        imagePath: null,
        needsMedia: true,
      },
    ],
  );
  assertEquals(merged.length, 1);
  assertEquals(merged[0].imagePath, "/tmp/100.thumb.jpg");
  assertEquals(merged[0].needsMedia, false);
});

Deno.test("sendMessage keeps existing chatCache intact instead of wiping it to null", async () => {
  const dir = await Deno.makeTempDir({ prefix: "line-gtk-send-cache-" });
  try {
    let chatCache: ChatCache | null = {
      version: CHAT_CACHE_VERSION,
      at: Date.now(),
      chats: [
        {
          mid: "u0123456789abcdef0123456789abcdef",
          name: "Alice",
          kind: "dm",
          picturePath: null,
          avatarPath: null,
          lastActivity: 100,
          unread: 0,
          preview: "old",
          muted: false,
        },
        {
          mid: "u11111111111111111111111111111111",
          name: "Bob",
          kind: "dm",
          picturePath: null,
          avatarPath: null,
          lastActivity: 90,
          unread: 0,
          preview: "bob",
          muted: false,
        },
      ],
    };
    const setCacheCalls: Array<ChatCache | null> = [];
    const okReplies: unknown[] = [];

    const service = createCommandService({
      getClient: () =>
        ({
          base: {
            talk: {
              sendMessage: () =>
                Promise.resolve({
                  id: "555",
                  createdTime: 200,
                  contentType: 0,
                }),
            },
          },
        }) as never,
      setClient: () => {},
      isListening: () => true,
      setAuthDead: () => {},
      getChatCache: () => chatCache,
      setChatCache: (c) => {
        setCacheCalls.push(c);
        chatCache = c;
      },
      msgCache: new Map(),
      contactIndex: new Map(),
      boxCursor: new Map(),
      avatarDir: dir,
      chatCachePath: join(dir, "chats.json"),
      storagePath: join(dir, "storage.json"),
      lineDevice: "ANDROIDSECONDARY",
      lineVersion: "26.6.2",
      refreshCachePolicy: () => Promise.resolve(policyFor("smart")),
      cachePolicy: () => policyFor("smart"),
      dedupe: (_k, fn) => fn(),
      storeBoxCursor: () => {},
      existingFile: () => Promise.resolve(null),
      loadDiskContacts: () => Promise.resolve(),
      saveDiskContacts: () => Promise.resolve(),
      refreshContactIndex: () => Promise.resolve(),
      hydrateAvatars: () => Promise.resolve(),
      hydratePreviews: () => Promise.resolve(),
      bumpMediaEpoch: () => 1,
      loadDiskMessages: () => Promise.resolve(null),
      saveDiskMessages: () => Promise.resolve(),
      forUiMessages: (m) => Promise.resolve(m),
      hydrateMedia: () => Promise.resolve(),
      summarizeTalkMessage: () => Promise.resolve({}),
      summarizeRawMessage: () => Promise.resolve({}),
      saveAuth: () => Promise.resolve(),
      loadAuth: () => Promise.resolve(null),
      loadAuthDevice: () => Promise.resolve("ANDROIDSECONDARY"),
      clearAuth: () => Promise.resolve(),
      myProfilePayload: () => Promise.resolve({}),
      patchE2eeGuards: () => {},
      startListen: () => {},
      sentMessagePayload: (sent, chatMid, text) => ({
        id: String(sent?.id ?? "1"),
        to: chatMid,
        text,
        createdTime: Number(sent?.createdTime ?? 0),
        mine: true,
      }),
      touchChatPreviewFromMessage: () => {},
      emitEvent: () => {},
      ok: (_id, res) => okReplies.push(res),
      fail: (_id, err) => {
        throw new Error(`unexpected fail: ${err}`);
      },
    });

    await service.sendMessage(
      1,
      "u0123456789abcdef0123456789abcdef",
      "hello",
    );
    assertEquals(setCacheCalls.length, 0);
    assertExists(chatCache);
    assertEquals(chatCache.chats.length, 2);
    assertEquals(okReplies.length, 1);
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});

Deno.test("NotesService.list syncs OTO accounts only once for a DM without notes", async () => {
  let syncCalls = 0;
  const service = new NotesService({
    authToken: "tok",
    profile: { mid: "u00000000000000000000000000000001" },
    deviceDetails: { appVersion: "26.6.2" },
    config: { timeout: 5_000 },
    request: { userAgent: "Line/26.6.2", systemType: "ANDROID\t26.6.2" },
    channel: {
      approveChannelAndIssueChannelToken: () =>
        Promise.resolve({ channelAccessToken: "chan-tok" }),
    },
    fetch: (input: string | URL | Request) => {
      const url = new URL(
        typeof input === "string"
          ? input
          : input instanceof URL
          ? input.href
          : input.url,
      );
      if (url.pathname.endsWith("/otoaccount/sync.json")) {
        syncCalls += 1;
        return Promise.resolve(
          Response.json({
            code: 0,
            message: "success",
            result: { updated: [], deleted: [] },
          }),
        );
      }
      throw new Error(`Unexpected fetch: ${url.pathname}`);
    },
  } as never);

  const page = await service.list(
    "u00000000000000000000000000000002",
    undefined,
    "dm",
  );
  assertEquals(page.notes.length, 0);
  assertEquals(syncCalls, 1);
});
