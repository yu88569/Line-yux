import { assertEquals } from "@std/assert";
import {
  CHAT_EVENT_METADATA_VERSION,
  formatChatEventText,
  hydrateChatEventNames,
  isStaleChatEventPreview,
  needsChatEventMetadataRefresh,
  parseChatEvent,
} from "../src/chat_events.ts";

const M1 = "u11111111111111111111111111111111";
const M2 = "u22222222222222222222222222222222";
const M3 = "u33333333333333333333333333333333";

Deno.test("parseChatEvent decodes all observed LINE LOC_KEY event kinds", () => {
  assertEquals(
    parseChatEvent({ LOC_KEY: "C_MJ", LOC_ARGS: M1 }, M1, "NONE"),
    null,
  );

  const joined = parseChatEvent(
    { LOC_KEY: "C_MJ", LOC_ARGS: M1 },
    M1,
    "CHATEVENT",
  );
  assertEquals(joined?.kind, "member_joined");
  assertEquals(joined?.actorMid, M1);
  assertEquals(joined?.targetMids, []);

  const left = parseChatEvent(
    { LOC_KEY: "C_ML", LOC_ARGS: M1 },
    M1,
    "CHATEVENT",
  );
  assertEquals(left?.kind, "member_left");
  assertEquals(left?.actorMid, M1);

  const invited = parseChatEvent(
    { LOC_KEY: "C_GI", LOC_ARGS: `${M1}\u001e${M2}\u001f${M3}` },
    M1,
    "CHATEVENT",
  );
  assertEquals(invited?.kind, "member_invited");
  assertEquals(invited?.actorMid, M1);
  assertEquals(invited?.targetMids, [M2, M3]);

  const ann = parseChatEvent(
    { LOC_KEY: "C_MA", LOC_ARGS: M1 },
    M1,
    "CHATEVENT",
  );
  assertEquals(ann?.kind, "announcement");
  assertEquals(ann?.actorMid, M1);

  const album = parseChatEvent(
    { LOC_KEY: "BB", LOC_ARGS: "Old name\u001eNew name" },
    M1,
    "CHATEVENT",
  );
  assertEquals(album?.kind, "album_renamed");
  assertEquals(album?.actorMid, M1);
  assertEquals(album?.oldName, "Old name");
  assertEquals(album?.newName, "New name");

  const unknown = parseChatEvent(
    { LOC_KEY: "UNKNOWN_KEY", LOC_ARGS: M1 },
    M1,
    "CHATEVENT",
  );
  assertEquals(unknown?.kind, "unknown");
  assertEquals(unknown?.locKey, "UNKNOWN_KEY");
});

Deno.test("needsChatEventMetadataRefresh and stale preview detection", () => {
  assertEquals(
    needsChatEventMetadataRefresh([{ contentType: "CHATEVENT" }]),
    true,
  );
  assertEquals(
    needsChatEventMetadataRefresh([{
      contentType: "CHATEVENT",
      chatEventMetadataVersion: CHAT_EVENT_METADATA_VERSION,
    }]),
    false,
  );
  assertEquals(isStaleChatEventPreview("เขา: [CHATEVENT]"), true);
  assertEquals(isStaleChatEventPreview("They: [CHATEVENT]"), true);
  assertEquals(isStaleChatEventPreview("สมชาย เข้าร่วมกลุ่ม"), false);
});

Deno.test("hydrateChatEventNames batches lookups and handles deleted accounts", async () => {
  const calls: string[][] = [];
  const runtime = {
    contactIndex: new Map([
      [M1, { name: "Alice", picturePath: null, kind: "dm", muted: false }],
    ]),
    senderNameCache: new Map<string, string>(),
    getContacts: (mids: string[]) => {
      calls.push(mids);
      return Promise.resolve([{ mid: M2, displayName: "Bob" }]);
    },
  };
  const messages: Record<string, unknown>[] = [
    {
      contentType: "CHATEVENT",
      chatEvent: parseChatEvent(
        { LOC_KEY: "C_GI", LOC_ARGS: `${M1}\u001e${M2}\u001f${M3}` },
        M1,
        "CHATEVENT",
      ),
    },
    {
      contentType: "CHATEVENT",
      chatEvent: parseChatEvent(
        { LOC_KEY: "C_ML", LOC_ARGS: M3 },
        M3,
        "CHATEVENT",
      ),
    },
  ];

  await hydrateChatEventNames(messages, runtime, true);
  assertEquals(calls, [[M2, M3]]);
  assertEquals(messages[0].text, "Alice เชิญ Bob เข้าร่วมกลุ่ม");
  assertEquals(messages[1].text, "มีสมาชิกออกจากกลุ่ม");

  // Re-running uses cached negative result and makes no extra RPC calls.
  await hydrateChatEventNames(messages, runtime, false);
  assertEquals(calls.length, 1);
  assertEquals(messages[0].text, "Alice invited Bob to the group");
  assertEquals(messages[1].text, "A member left the group");
});

Deno.test("formatChatEventText renders Thai and English fallbacks", () => {
  assertEquals(
    formatChatEventText({ kind: "member_joined", actorName: "สมชาย" }, true),
    "สมชาย เข้าร่วมกลุ่ม",
  );
  assertEquals(
    formatChatEventText({ kind: "member_left", actorName: "" }, false),
    "A member left the group",
  );
  assertEquals(
    formatChatEventText(
      { kind: "album_renamed", actorName: "Ann", newName: "Trip" },
      true,
    ),
    'Ann เปลี่ยนชื่ออัลบั้มเป็น "Trip"',
  );
});
