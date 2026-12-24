import { assertEquals } from "@std/assert";
import { InternalError } from "@evex/linejs/base";
import { type CommandRuntime, createCommandService } from "../src/commands.ts";

Deno.test("text sends with E2EE and reports encryption failure without fallback", async () => {
  const calls: unknown[] = [];
  const failures: unknown[] = [];
  const runtime = {
    getClient: () => ({
      base: {
        talk: {
          sendMessage: (options: unknown) => {
            calls.push(options);
            return Promise.reject(new Error("encryption failed"));
          },
        },
      },
      getChat: () => {
        throw new Error("unexpected fallback");
      },
    }),
    fail: (_id: unknown, error: unknown) => failures.push(error),
  } as unknown as CommandRuntime;
  await createCommandService(runtime).sendMessage(1, "chat", "hello");
  assertEquals(calls, [{ to: "chat", text: "hello", e2ee: true }]);
  assertEquals(failures, ["encryption failed"]);
});

Deno.test("known Official Account sends command text with e2ee=false directly", async () => {
  const oaMid = `u${"9".repeat(32)}`;
  const calls: unknown[] = [];
  const results: unknown[] = [];
  const runtime = {
    getClient: () => ({
      base: {
        talk: {
          sendMessage: (options: unknown) => {
            calls.push(options);
            return Promise.resolve({ id: "oa-msg-1", createdTime: 1000 });
          },
        },
      },
    }),
    contactIndex: new Map([[oaMid, {
      name: "Official Bot",
      picturePath: null,
      kind: "bot",
      muted: false,
    }]]),
    msgCache: new Map(),
    sentMessagePayload: (_sent: unknown, chatMid: string, text: string) => ({
      id: "oa-msg-1",
      chatMid,
      text,
    }),
    touchChatPreviewFromMessage: () => {},
    ok: (_id: unknown, result: unknown) => results.push(result),
    fail: (_id: unknown, error: unknown) => {
      throw new Error(`unexpected failure: ${error}`);
    },
  } as unknown as CommandRuntime;
  await createCommandService(runtime).sendMessage(1, oaMid, "/help");
  assertEquals(calls, [{ to: oaMid, text: "/help", e2ee: false }]);
  assertEquals(results, [{
    message: { id: "oa-msg-1", chatMid: oaMid, text: "/help" },
  }]);
});

Deno.test("uncached Official Account retries text with e2ee=false after Not support E2EE", async () => {
  const oaMid = `u${"8".repeat(32)}`;
  const calls: Record<string, unknown>[] = [];
  const results: unknown[] = [];
  const runtime = {
    getClient: () => ({
      base: {
        talk: {
          sendMessage: (options: Record<string, unknown>) => {
            calls.push(options);
            if (options.e2ee === true) {
              return Promise.reject(
                new InternalError("Not support E2EE", oaMid),
              );
            }
            return Promise.resolve({ id: "oa-msg-2", createdTime: 2000 });
          },
        },
      },
    }),
    contactIndex: new Map(),
    msgCache: new Map(),
    sentMessagePayload: (_sent: unknown, chatMid: string, text: string) => ({
      id: "oa-msg-2",
      chatMid,
      text,
    }),
    touchChatPreviewFromMessage: () => {},
    ok: (_id: unknown, result: unknown) => results.push(result),
    fail: (_id: unknown, error: unknown) => {
      throw new Error(`unexpected failure: ${error}`);
    },
  } as unknown as CommandRuntime;
  await createCommandService(runtime).sendMessage(1, oaMid, "/help");
  assertEquals(calls, [
    { to: oaMid, text: "/help", e2ee: true },
    { to: oaMid, text: "/help", e2ee: false },
  ]);
  assertEquals(results, [{
    message: { id: "oa-msg-2", chatMid: oaMid, text: "/help" },
  }]);
});
