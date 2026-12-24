import { historyCursor, mergeHistory } from "./history.ts";
import { needsFlexMetadataRefresh } from "./message_view.ts";
import type { Location } from "@evex/linejs-types";
import {
  LOCATION_METADATA_VERSION,
  needsLocationMetadataRefresh,
  parseLocation,
} from "./locations.ts";
import { parseReply } from "./replies.ts";
import { needsAlbumMetadataRefresh } from "./albums.ts";
import { needsChatEventMetadataRefresh } from "./chat_events.ts";
import type { Client, TalkMessage } from "@evex/linejs";
import { loginWithAuthToken, loginWithQR } from "./line_login.ts";
import { join } from "@std/path";
import { atomicWriteJson, CachedFileStorage } from "./storage.ts";
import type { CachePolicy } from "./cache_policy.ts";
import { friendName, picturePathOf } from "./contacts.ts";
import {
  CHAT_CACHE_VERSION,
  type ChatCache,
  chatInfo,
  type ChatRow,
  type ContactInfo,
  fallbackKindForMid,
  isOfficialAccountMid,
} from "./chat_identity.ts";
import {
  formatProtocolError,
  isE2EEUnsupportedError,
} from "./outgoing_media.ts";
import {
  classifyPasswordLoginFailure,
  type LineDevice,
  parsePasswordCredentials,
  type PasswordLoginDiagnostic,
} from "./auth.ts";
import { loginWithPassword } from "./password_login.ts";
import {
  attachmentName,
  attachmentSize,
  needsFileMetadataRefresh,
} from "./file_metadata.ts";

type Json = Record<string, unknown>;
type BoxCursor = { messageId: bigint | number; deliveredTime: bigint | number };

export type CommandRuntime = {
  getClient: () => Client | null;
  setClient: (client: Client, device?: LineDevice) => void;
  cancelBootRestore?: () => void;
  isListening: () => boolean;
  setAuthDead: (dead: boolean) => void;
  getChatCache: () => ChatCache | null;
  setChatCache: (cache: ChatCache | null) => void;
  msgCache: Map<string, { at: number; messages: Json[] }>;
  contactIndex: Map<string, ContactInfo>;
  boxCursor: Map<string, BoxCursor>;
  avatarDir: string;
  chatCachePath: string;
  storagePath: string;
  lineDevice: LineDevice;
  lineVersion: string;
  lineLegy?: Parameters<typeof loginWithAuthToken>[1]["legy"];
  refreshCachePolicy: () => Promise<CachePolicy>;
  cachePolicy: () => CachePolicy;
  dedupe: <T>(key: string, fn: () => Promise<T>) => Promise<T>;
  storeBoxCursor: (
    mid: string,
    value?: { messageId?: unknown; deliveredTime?: unknown } | null,
  ) => void;
  existingFile: (path: string) => Promise<string | null>;
  loadDiskContacts: () => Promise<void>;
  saveDiskContacts: () => Promise<void>;
  refreshContactIndex: (
    force?: boolean,
    knownBoxUserMids?: string[],
  ) => Promise<void>;
  hydrateAvatars: (chats: ChatRow[]) => Promise<void>;
  hydratePreviews: (chats: ChatRow[]) => Promise<void>;
  bumpMediaEpoch: (chatMid: string) => number;
  rememberRawMessages?: (chatMid: string, messages: unknown[]) => void;
  loadDiskMessages: (chatMid: string) => Promise<Json[] | null>;
  saveDiskMessages: (chatMid: string, messages: Json[]) => Promise<void>;
  forUiMessages: (messages: Json[]) => Promise<Json[]>;
  hydrateMedia: (messages: Json[], chatMid: string) => Promise<void>;
  summarizeTalkMessage: (
    message: TalkMessage,
    opts?: { withMedia?: boolean; resolveChatEventNames?: boolean },
  ) => Promise<Json>;
  summarizeRawMessage: (
    raw: unknown,
    opts?: { withMedia?: boolean; resolveChatEventNames?: boolean },
  ) => Promise<Json>;
  saveAuth: (token: string, device?: LineDevice) => Promise<void>;
  loadAuth: () => Promise<string | null>;
  loadAuthDevice: () => Promise<LineDevice>;
  clearAuth: () => Promise<void>;
  myProfilePayload: (profile: {
    mid: string;
    displayName?: string;
    statusMessage?: string;
  }) => Promise<Json>;
  patchE2eeGuards: () => void;
  startListen: () => void;
  sentMessagePayload: (
    sent:
      | { id?: unknown; createdTime?: unknown; contentType?: unknown }
      | null
      | undefined,
    chatMid: string,
    text: string,
  ) => Json;
  touchChatPreviewFromMessage: (message: Json) => void;
  emitEvent: (event: string, payload?: Json) => void;
  ok: (id: number | string | null, result?: unknown) => void;
  fail: (id: number | string | null, error: string) => void;
  reportPasswordLoginFailure?: (diagnostic: PasswordLoginDiagnostic) => void;
};

export function createCommandService(runtime: CommandRuntime) {
  const {
    msgCache,
    contactIndex,
    boxCursor,
    avatarDir,
    chatCachePath,
    storagePath,
    lineDevice: LINE_DEVICE,
    lineVersion: LINE_VERSION,
    refreshCachePolicy,
    cachePolicy,
    dedupe,
    storeBoxCursor,
    existingFile,
    loadDiskContacts,
    saveDiskContacts,
    refreshContactIndex,
    hydrateAvatars,
    hydratePreviews,
    bumpMediaEpoch,
    loadDiskMessages,
    saveDiskMessages,
    forUiMessages,
    hydrateMedia,
    summarizeTalkMessage,
    summarizeRawMessage,
    saveAuth,
    loadAuth,
    loadAuthDevice,
    clearAuth,
    myProfilePayload,
    patchE2eeGuards,
    startListen,
    sentMessagePayload,
    touchChatPreviewFromMessage,
    emitEvent,
    ok,
    fail,
  } = runtime;

  async function mapBounded<T, R>(
    items: T[],
    concurrency: number,
    worker: (item: T, index: number) => Promise<R>,
  ): Promise<R[]> {
    const out = new Array<R>(items.length);
    let next = 0;
    async function run() {
      while (next < items.length) {
        const idx = next++;
        out[idx] = await worker(items[idx], idx);
      }
    }
    await Promise.all(
      Array.from(
        { length: Math.min(concurrency, Math.max(items.length, 1)) },
        () => run(),
      ),
    );
    return out;
  }

  async function doMarkRead(
    id: number | string | null,
    chatMid: string,
    lastMessageId: string,
  ) {
    const client = runtime.getClient();
    const chatCache = runtime.getChatCache();
    if (!client) {
      // Soft-fail: opening a chat during restore shouldn't toast loudly.
      ok(id, { marked: false, skipped: "not_logged_in" });
      return;
    }
    if (!chatMid || !lastMessageId) {
      ok(id, { marked: false, skipped: "missing_ids" });
      return;
    }
    try {
      const requestSequence = client.base.getReqseq;
      const seq = typeof requestSequence === "function"
        ? await requestSequence.call(client.base)
        : Number(requestSequence);
      // thrift STRING (ftype 11) — must be string, not i64/bigint
      await client.base.talk.sendChatChecked({
        chatMid: String(chatMid),
        lastMessageId: String(lastMessageId),
        seq,
      });
      if (chatCache) {
        const row = chatCache.chats.find((x) => x.mid === chatMid);
        if (row && row.unread !== 0) {
          row.unread = 0;
          chatCache.version = CHAT_CACHE_VERSION;
          try {
            await atomicWriteJson(chatCachePath, chatCache);
          } catch (error) {
            console.error("[mark_read-cache]", chatMid, error);
          }
        }
      }
      ok(id, { marked: true, chatMid, lastMessageId: String(lastMessageId) });
    } catch (e) {
      console.error("[mark_read]", e);
      // Soft-fail — mark-read is best-effort.
      ok(id, {
        marked: false,
        error: e instanceof Error ? e.message : String(e),
      });
    }
  }

  async function doLoginQr(id: number | string | null) {
    runtime.cancelBootRestore?.();
    runtime.setAuthDead(false);
    const storage = new CachedFileStorage(storagePath);
    // Docs: QR defaults to ANDROIDSECONDARY for call-capable sessions.
    const device = LINE_DEVICE === "DESKTOPWIN"
      ? "ANDROIDSECONDARY"
      : LINE_DEVICE;
    const client = await loginWithQR(
      {
        onReceiveQRUrl: (url) => emitEvent("qr", { url }),
        onPincodeRequest: (pin) => emitEvent("pin", { pin }),
      },
      { device, version: LINE_VERSION, legy: runtime.lineLegy, storage },
    );
    runtime.setClient(client, device);
    await saveAuth(client.authToken, device);
    const profile = client.base.profile ?? await client.getMyProfile();
    patchE2eeGuards();
    await startListen();
    ok(id, { ...(await myProfilePayload(profile)), device });
  }

  async function doLoginPassword(id: number | string | null, params: unknown) {
    const credentials = parsePasswordCredentials(params);
    if (!credentials) {
      fail(id, "invalid_login_credentials");
      return;
    }
    try {
      runtime.cancelBootRestore?.();
      runtime.setAuthDead(false);
      const device = LINE_DEVICE === "DESKTOPWIN"
        ? "ANDROIDSECONDARY"
        : LINE_DEVICE;
      const client = await loginWithPassword(
        {
          ...credentials,
          onPincodeRequest: (pin) => emitEvent("pin", { pin }),
        },
        {
          device,
          version: LINE_VERSION,
          legy: runtime.lineLegy,
          storage: new CachedFileStorage(storagePath),
        },
      );
      runtime.setClient(client, device);
      await saveAuth(client.authToken, device);
      const profile = client.base.profile ?? await client.getMyProfile();
      patchE2eeGuards();
      await startListen();
      ok(id, { ...(await myProfilePayload(profile)), device });
    } catch (error) {
      const { messageKey, ...diagnostic } = classifyPasswordLoginFailure(
        error,
      );
      runtime.reportPasswordLoginFailure?.(diagnostic);
      fail(id, messageKey);
    }
  }

  async function doLoginToken(id: number | string | null, token?: string) {
    runtime.cancelBootRestore?.();
    runtime.setAuthDead(false);
    let client = runtime.getClient();
    // Already restored (e.g. boot auto-login) — just return the profile.
    if (client && runtime.isListening()) {
      try {
        const profile = client.base.profile ?? await client.getMyProfile();
        ok(id, {
          ...(await myProfilePayload(profile)),
          device: await loadAuthDevice(),
        });
        return;
      } catch {
        /* fall through and re-auth */
      }
    }
    const auth = token?.trim() || (await loadAuth());
    if (!auth) {
      fail(id, "no_auth_token");
      return;
    }
    const storage = new CachedFileStorage(storagePath);
    let device = await loadAuthDevice();
    // Migrate legacy DESKTOPWIN sessions — tokens are device-bound; force re-QR.
    if (device === "DESKTOPWIN") {
      await clearAuth();
      fail(id, "relogin_android_required");
      return;
    }
    if (device !== "ANDROID" && device !== "ANDROIDSECONDARY") {
      device = "ANDROIDSECONDARY";
    }
    client = await loginWithAuthToken(auth, {
      device: device as "ANDROID" | "ANDROIDSECONDARY",
      version: LINE_VERSION,
      legy: runtime.lineLegy,
      storage,
    });
    runtime.setClient(client, device);
    await saveAuth(client.authToken, device);
    const profile = client.base.profile ?? await client.getMyProfile();
    patchE2eeGuards();
    await startListen();
    ok(id, {
      ...(await myProfilePayload(profile)),
      device,
    });
  }

  async function loadDiskChatCache(): Promise<ChatRow[] | null> {
    try {
      await refreshCachePolicy();
      const raw = JSON.parse(await Deno.readTextFile(chatCachePath));
      if (
        raw?.version === CHAT_CACHE_VERSION &&
        Array.isArray(raw?.chats) &&
        Date.now() - Number(raw.at || 0) < cachePolicy().diskChat
      ) {
        return raw.chats as ChatRow[];
      }
    } catch { /* miss */ }
    return null;
  }

  async function doListChats(id: number | string | null, force = false) {
    const client = runtime.getClient();
    let chatCache = runtime.getChatCache();
    if (!client) {
      fail(id, "not_logged_in");
      return;
    }

    await refreshCachePolicy();
    await dedupe(`list_chats:${force}`, async () => {
      if (
        !force && chatCache && Date.now() - chatCache.at < cachePolicy().memChat
      ) {
        ok(id, {
          chats: chatCache.chats,
          count: chatCache.chats.length,
          cached: true,
        });
        return;
      }

      // Instant warm start from disk while we refresh (event, not second ok).
      let diskChats: ChatRow[] | null = null;
      if (!force) {
        diskChats = await loadDiskChatCache();
        if (diskChats?.length) {
          emitEvent("chats", {
            chats: diskChats,
            count: diskChats.length,
            cached: true,
          });
          emitEvent("progress", { scope: "chats", state: "ready" });
        }
      }

      emitEvent("progress", { scope: "chats", state: "loading" });

      const prevByMid = new Map<string, ChatRow>();
      for (const row of diskChats ?? []) prevByMid.set(row.mid, row);
      for (const row of chatCache?.chats ?? []) prevByMid.set(row.mid, row);

      const byMid = new Map<string, ChatRow>();
      const boxUserMids: string[] = [];

      // 1) Recent boxes (cheap + ordering)
      try {
        const boxes = await client!.base.talk.getMessageBoxes({
          messageBoxListRequest: { withUnreadCount: true },
        });
        for (const box of boxes.messageBoxes ?? []) {
          const mid = String(box.id ?? "");
          if (!mid) continue;
          if (mid.startsWith("u")) boxUserMids.push(mid);
          storeBoxCursor(mid, box.lastDeliveredMessageId);
          const prevPreview = prevByMid.get(mid)?.preview ?? "";
          byMid.set(mid, {
            mid,
            name: contactIndex.get(mid)?.name || mid,
            kind: contactIndex.get(mid)?.kind || fallbackKindForMid(mid),
            avatarPath: await existingFile(join(avatarDir, `${mid}.jpg`)),
            picturePath: contactIndex.get(mid)?.picturePath ?? null,
            lastActivity: Number(
              box.lastDeliveredMessageId?.deliveredTime ?? 0,
            ),
            unread: Number(box.unreadCount ?? 0),
            preview: prevPreview,
            muted: !!contactIndex.get(mid)?.muted,
          });
        }
      } catch (e) {
        console.error("[list_chats] boxes", e);
      }

      // 2) Contacts + bots/OA & 3) Groups in parallel
      const contactsTask = (async () => {
        try {
          await loadDiskContacts();
          await refreshContactIndex(false, boxUserMids);
          for (const [mid, info] of contactIndex) {
            const prev = byMid.get(mid);
            if (prev) {
              prev.name = info.name;
              prev.kind = info.kind;
              prev.picturePath = info.picturePath;
              prev.muted = !!info.muted;
              if (!prev.avatarPath) {
                prev.avatarPath = await existingFile(
                  join(avatarDir, `${mid}.jpg`),
                );
              }
            } else {
              byMid.set(mid, {
                mid,
                name: info.name,
                kind: info.kind,
                picturePath: info.picturePath,
                avatarPath: await existingFile(join(avatarDir, `${mid}.jpg`)),
                lastActivity: 0,
                unread: 0,
                preview: prevByMid.get(mid)?.preview ?? "",
                muted: !!info.muted,
              });
            }
          }
        } catch (e) {
          console.error("[list_chats] contacts", e);
          // fallback: friends only
          try {
            const users = await client!.fetchUsers();
            for (const user of users) {
              const name = friendName(user);
              const picturePath = picturePathOf(
                user as unknown as Record<string, unknown>,
              );
              contactIndex.set(user.mid, {
                name,
                picturePath,
                kind: "dm",
                muted: false,
              });
              const prev = byMid.get(user.mid);
              if (prev) {
                prev.name = name;
                prev.picturePath = picturePath;
              }
            }
          } catch (e2) {
            console.error("[list_chats] users fallback", e2);
          }
        }
      })();

      const groupsTask = (async () => {
        try {
          const joined = await client!.fetchJoinedChats();
          return joined;
        } catch (e) {
          console.error("[list_chats] groups", e);
          return null;
        }
      })();

      const [, joinedChats] = await Promise.all([contactsTask, groupsTask]);
      if (joinedChats) {
        let updatedGroups = false;
        for (const chat of joinedChats) {
          const prev = byMid.get(chat.mid);
          const info = chatInfo(chat.mid, chat.raw);
          info.picturePath ??= prev?.picturePath ?? null;
          contactIndex.set(chat.mid, info);
          updatedGroups = true;
          byMid.set(chat.mid, {
            mid: chat.mid,
            name: info.name,
            kind: info.kind,
            lastActivity: prev?.lastActivity ?? 0,
            unread: prev?.unread ?? 0,
            preview: prev?.preview ?? prevByMid.get(chat.mid)?.preview ?? "",
            picturePath: info.picturePath,
            avatarPath: prev?.avatarPath ?? null,
            muted: info.muted,
          });
        }
        if (updatedGroups) {
          await saveDiskContacts();
        }
      }

      const chats = [...byMid.values()].sort((a, b) => {
        if (b.lastActivity !== a.lastActivity) {
          return b.lastActivity - a.lastActivity;
        }
        return a.name.localeCompare(b.name);
      });

      chatCache = { version: CHAT_CACHE_VERSION, at: Date.now(), chats };
      runtime.setChatCache(chatCache);
      try {
        await atomicWriteJson(chatCachePath, chatCache);
      } catch (error) {
        console.error("[chat-list-cache]", error);
      }

      ok(id, { chats, count: chats.length, cached: false });
      emitEvent("progress", {
        scope: "chats",
        state: chats.length ? "ready" : "empty",
      });

      // Background fills — CDN avatars + last-message previews (throttled)
      hydrateAvatars(chats);
      hydratePreviews(chats);
    });
  }

  const history = new Map<string, Json[]>();
  let historyClient: Client | null = null;
  let historyEpoch = 0;
  const historyWrites = new Map<string, Promise<Json[]>>();
  async function clearHistory() {
    history.clear();
    historyEpoch++;
    await Promise.allSettled([...historyWrites.values()]);
  }
  async function commitHistory(
    chatMid: string,
    incoming: Json[],
    client: Client,
    epoch: number,
  ): Promise<Json[]> {
    const previous = historyWrites.get(chatMid) ?? Promise.resolve([]);
    const write = previous.catch(() => []).then(async () => {
      if (runtime.getClient() !== client || epoch !== historyEpoch) {
        throw new Error("session_changed");
      }
      const old = history.get(chatMid) ?? msgCache.get(chatMid)?.messages ??
        await loadDiskMessages(chatMid) ?? [];
      if (runtime.getClient() !== client || epoch !== historyEpoch) {
        throw new Error("session_changed");
      }
      const merged = mergeHistory(old, incoming);
      history.set(chatMid, merged);
      msgCache.set(chatMid, { at: Date.now(), messages: merged });
      await saveDiskMessages(chatMid, merged);
      if (runtime.getClient() !== client || epoch !== historyEpoch) {
        throw new Error("session_changed");
      }
      return merged;
    });
    historyWrites.set(chatMid, write);
    try {
      return await write;
    } finally {
      if (historyWrites.get(chatMid) === write) historyWrites.delete(chatMid);
    }
  }
  function scopeHistory(client: Client) {
    if (historyClient !== client) {
      history.clear();
      historyEpoch++;
      historyClient = client;
    }
  }
  const forcedRefreshes = new Map<string, Promise<void>>();
  async function doFetchMessages(
    id: number | string | null,
    chatMid: string,
    limit = 50,
    force = false,
    background = false,
  ) {
    if (!force) {
      return await fetchMessagesInner(id, chatMid, limit, false, background);
    }
    const previous = forcedRefreshes.get(chatMid) ?? Promise.resolve();
    const current = previous.catch(() => {}).then(() =>
      fetchMessagesInner(id, chatMid, limit, true, background)
    );
    forcedRefreshes.set(chatMid, current);
    try {
      await current;
    } finally {
      if (forcedRefreshes.get(chatMid) === current) {
        forcedRefreshes.delete(chatMid);
      }
    }
  }

  async function fetchMessagesInner(
    id: number | string | null,
    chatMid: string,
    limit = 50,
    force = false,
    background = false,
  ) {
    const client = runtime.getClient();
    if (!client) {
      fail(id, "not_logged_in");
      return;
    }
    if (!chatMid) {
      fail(id, "missing_chat");
      return;
    }

    scopeHistory(client);
    const requestEpoch = historyEpoch;
    await refreshCachePolicy();
    const latestForUi = (messages: Json[]) =>
      forUiMessages(messages.slice(-limit));
    const progress = (payload: Json) => {
      if (!background) emitEvent("progress", payload);
    };
    const result = await dedupe(
      `msgs:${chatMid}:${limit}:${force}${force ? `:${id}` : ""}`,
      async () => {
        bumpMediaEpoch(chatMid); // cancel any prior hydrate for this chat
        const cached = msgCache.get(chatMid);
        if (
          !force && cached && Date.now() - cached.at < cachePolicy().memMsg &&
          !cached.messages.some((message) =>
            !historyCursor(message.historyCursor)
          ) &&
          !needsFlexMetadataRefresh(cached.messages) &&
          !needsFileMetadataRefresh(cached.messages) &&
          !needsAlbumMetadataRefresh(cached.messages) &&
          !needsLocationMetadataRefresh(cached.messages) &&
          !needsChatEventMetadataRefresh(cached.messages) &&
          cached.messages.every((message) => Array.isArray(message.reactions))
        ) {
          const ui = await latestForUi(cached.messages);
          hydrateMedia(ui, chatMid);
          return { messages: ui, cached: true };
        }

        if (!force) {
          const disk = await loadDiskMessages(chatMid);
          let warm = cached?.messages;
          if (disk?.length) {
            warm = mergeHistory(history.get(chatMid) ?? [], disk);
            history.set(chatMid, warm);
            msgCache.set(chatMid, { at: Date.now(), messages: warm });
          }
          if (warm?.length) {
            const ui = await latestForUi(warm);
            emitEvent("messages", { chatMid, messages: ui, cached: true });
            progress({ scope: "messages", chatMid, state: "ready" });
            hydrateMedia(ui, chatMid);
          }
        }

        progress({ scope: "messages", chatMid, state: "loading" });

        try {
          let out: Json[] = [];

          // Fast 1-RPC path whenever boxCursor is known (works for DMs and groups).
          // Fall back to Chat helper for groups only if boxCursor is absent or fails.
          const hasGroupCursor = chatMid.startsWith("c") &&
            boxCursor.has(chatMid);
          let usedBoxes = !chatMid.startsWith("c") || hasGroupCursor;
          if (!usedBoxes) {
            try {
              const chat = await client!.getChat(chatMid);
              const messages = await chat.fetchMessages(limit);
              out = await mapBounded(
                messages,
                8,
                (m) =>
                  summarizeTalkMessage(m, {
                    withMedia: false,
                    resolveChatEventNames: false,
                  }),
              );
            } catch {
              usedBoxes = true;
            }
          }

          if (usedBoxes || !out.length) {
            let cursor = boxCursor.get(chatMid);
            if (!cursor) {
              const boxes = await client!.base.talk.getMessageBoxes({
                messageBoxListRequest: {},
              });
              for (const box of boxes.messageBoxes ?? []) {
                const mid = String(box.id ?? "");
                storeBoxCursor(mid, box.lastDeliveredMessageId);
              }
              cursor = boxCursor.get(chatMid);
            }
            if (!cursor) {
              if (chatMid.startsWith("c")) {
                try {
                  const chat = await client!.getChat(chatMid);
                  const messages = await chat.fetchMessages(limit);
                  out = await mapBounded(
                    messages,
                    8,
                    (m) =>
                      summarizeTalkMessage(m, {
                        withMedia: false,
                        resolveChatEventNames: false,
                      }),
                  );
                } catch { /* fall through to empty */ }
              }
              if (!out.length) {
                msgCache.set(chatMid, { at: Date.now(), messages: [] });
                progress({
                  scope: "messages",
                  chatMid,
                  state: "empty",
                });
                return { messages: [], cached: false };
              }
            } else {
              const messages = await client!.base.talk
                .getPreviousMessagesV2WithRequest({
                  request: {
                    messageBoxId: chatMid,
                    endMessageId: {
                      messageId: cursor.messageId,
                      deliveredTime: cursor.deliveredTime,
                    },
                    messagesCount: limit,
                  },
                });
              runtime.rememberRawMessages?.(chatMid, messages);
              const summarized = await mapBounded(messages, 8, async (raw) => {
                try {
                  const meta =
                    (raw as { contentMetadata?: Record<string, string> })
                      .contentMetadata;
                  if (meta?.BOT_CHECK || meta?.BOT_ORIGIN) {
                    const from = String(
                      (raw as { from?: string }).from ?? chatMid,
                    );
                    const cur = contactIndex.get(from);
                    if (cur) cur.kind = "bot";
                    else if (from === chatMid && from.startsWith("u")) {
                      contactIndex.set(from, {
                        name: from,
                        picturePath: null,
                        kind: "bot",
                        muted: false,
                      });
                    }
                  }
                  return await summarizeRawMessage(raw, {
                    withMedia: false,
                    resolveChatEventNames: false,
                  });
                } catch (e) {
                  console.error("[fetch msg skip]", e);
                  return null;
                }
              });
              out = summarized.filter((m): m is Json => m !== null);
            }
          }

          const previous = new Map(
            (history.get(chatMid) ?? msgCache.get(chatMid)?.messages ?? []).map(
              (
                m,
              ) => [String(m.id), m],
            ),
          );
          for (const message of out) {
            if (message.contentType !== "FILE") continue;
            const downloaded = previous.get(String(message.id));
            if (typeof downloaded?.filePath !== "string") continue;
            message.filePath = downloaded.filePath;
            message.fileSize = attachmentSize(downloaded.fileSize) ??
              message.fileSize;
            message.fileName = attachmentName(message.fileName) ||
              attachmentName(downloaded.fileName);
            message.text = message.fileName || "[File]";
          }
          if (runtime.getClient() !== client || requestEpoch !== historyEpoch) {
            throw new Error("session_changed");
          }
          out = await commitHistory(chatMid, out, client, requestEpoch);
          const messages = await latestForUi(out);
          progress({
            scope: "messages",
            chatMid,
            state: out.length ? "ready" : "empty",
          });

          hydrateMedia(messages, chatMid);
          return { messages, cached: false };
        } catch (e) {
          progress({
            scope: "messages",
            chatMid,
            state: "error",
            error: String(e),
          });
          throw e;
        }
      },
    ).then((result) => ({ result }), (error: unknown) => ({ error }));
    if ("error" in result) {
      fail(
        id,
        result.error instanceof Error
          ? result.error.message
          : String(result.error),
      );
    } else {
      ok(id, result.result);
    }
  }

  async function fetchOlderMessages(
    id: number | string | null,
    chatMid: string,
    beforeValue: unknown,
  ) {
    const client = runtime.getClient();
    const before = historyCursor(beforeValue);
    if (!client) {
      fail(id, "not_logged_in");
      return;
    }
    if (!chatMid || !before) {
      fail(id, "invalid_history_cursor");
      return;
    }
    scopeHistory(client);
    const requestEpoch = historyEpoch;
    try {
      const raw = await client.base.talk.getPreviousMessagesV2WithRequest({
        request: {
          messageBoxId: chatMid,
          endMessageId: {
            messageId: BigInt(before.messageId),
            deliveredTime: BigInt(before.deliveredTime),
          },
          messagesCount: 41,
        },
      });
      runtime.rememberRawMessages?.(chatMid, raw);
      const next = raw.length ? historyCursor(raw[raw.length - 1]) : null;
      const filtered = raw.filter((message) =>
        String(message.id) !== before.messageId
      );
      const page = await mapBounded(
        filtered,
        8,
        (message) =>
          summarizeRawMessage(message, {
            withMedia: false,
            resolveChatEventNames: false,
          }),
      );
      if (runtime.getClient() !== client || requestEpoch !== historyEpoch) {
        throw new Error("session_changed");
      }
      await commitHistory(chatMid, page, client, requestEpoch);
      const uiPage = await forUiMessages(page);
      ok(id, {
        messages: uiPage,
        before: next,
        hasMore: raw.length >= 41 && next !== null &&
          next.messageId !== before.messageId,
      });
      hydrateMedia(uiPage, chatMid);
    } catch (error) {
      fail(id, error instanceof Error ? error.message : String(error));
    }
  }

  async function doSend(
    id: number | string | null,
    chatMid: string,
    text: string,
    replyValue?: unknown,
  ) {
    let reply;
    try {
      reply = parseReply(replyValue, chatMid);
    } catch {
      fail(id, "invalid_reply");
      return;
    }
    const relation = reply ? { relatedMessageId: reply.id } : {};
    const client = runtime.getClient();
    if (!client) {
      fail(id, "not_logged_in");
      return;
    }
    if (!text.trim()) {
      fail(id, "empty_message");
      return;
    }

    let sent:
      | { id?: unknown; createdTime?: unknown; contentType?: unknown }
      | null = null;

    const useE2EE = !isOfficialAccountMid(chatMid, runtime.contactIndex);
    try {
      sent = await client.base.talk.sendMessage({
        to: chatMid,
        text,
        e2ee: useE2EE,
        ...relation,
      }) as unknown as typeof sent;
    } catch (error) {
      if (useE2EE && isE2EEUnsupportedError(error)) {
        try {
          sent = await client.base.talk.sendMessage({
            to: chatMid,
            text,
            e2ee: false,
            ...relation,
          }) as unknown as typeof sent;
        } catch (plainError) {
          fail(id, formatProtocolError(plainError, "send_failed"));
          return;
        }
      } else {
        fail(id, formatProtocolError(error, "send_failed"));
        return;
      }
    }

    msgCache.delete(chatMid);
    const message = {
      ...sentMessagePayload(sent, chatMid, text),
      ...(reply ? { reply } : {}),
    };
    touchChatPreviewFromMessage(message);
    ok(id, { message });
  }

  async function sendLocation(
    id: number | string | null,
    chatMid: string,
    value: unknown,
  ) {
    const location = parseLocation(value);
    if (!location) {
      fail(id, "invalid_location");
      return;
    }
    if (!/^[ucr][0-9a-f]{32}$/.test(chatMid)) {
      fail(id, "invalid_chat");
      return;
    }
    const client = runtime.getClient();
    if (!client) {
      fail(id, "not_logged_in");
      return;
    }
    try {
      const sent = await client.base.talk.sendMessage({
        to: chatMid,
        contentType: "LOCATION",
        // Thrift omits absent optional fields despite the generated required properties.
        location: location as Location,
      });
      const message = {
        ...sentMessagePayload(
          sent,
          chatMid,
          location.title || location.address || "[Location]",
        ),
        contentType: "LOCATION",
        location,
        locationMetadataVersion: LOCATION_METADATA_VERSION,
      };
      msgCache.delete(chatMid);
      touchChatPreviewFromMessage(message);
      ok(id, { message });
    } catch (e) {
      fail(id, e instanceof Error ? e.message : String(e));
    }
  }

  return {
    sendLocation,
    markRead: doMarkRead,
    loginQr: doLoginQr,
    loginPassword: doLoginPassword,
    loginToken: doLoginToken,
    listChats: doListChats,
    fetchMessages: doFetchMessages,
    fetchOlderMessages,
    clearHistory,
    sendMessage: doSend,
  };
}
