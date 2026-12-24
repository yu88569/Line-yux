import { assertEquals, assertStringIncludes } from "@std/assert";
import { Client } from "@evex/linejs";
import { BaseClient, InternalError } from "@evex/linejs/base";
import { Buffer } from "node:buffer";
import { join } from "@std/path";
import {
  createOutgoingMedia,
  type OutgoingMediaRuntime,
} from "../src/outgoing_media.ts";

function makeRuntime(
  client: Client,
  directory: string,
  overrides: Partial<OutgoingMediaRuntime> = {},
): {
  runtime: OutgoingMediaRuntime;
  getResult: () => unknown;
  getFailure: () => string | null;
} {
  const pathFor = (id: string, ext = "jpg") => join(directory, `${id}.${ext}`);
  let result: unknown = null;
  let failure: string | null = null;
  const runtime: OutgoingMediaRuntime = {
    getClient: () => client,
    mediaDir: directory,
    mediaDest: pathFor,
    fullDest: pathFor,
    thumbDest: pathFor,
    existingFile: () => Promise.resolve(null),
    existingImage: () => Promise.resolve(null),
    isImageBytes: () => false,
    writeImageFile: () => Promise.resolve(null),
    writeFullImage: () => Promise.resolve(null),
    refetchMessageData: () => Promise.resolve(null),
    uiMediaPath: () => Promise.resolve(null),
    isPreviewOrThumbImage: () => Promise.resolve(false),
    normType: (value) => String(value),
    getCachedMessages: () => undefined,
    updateDownloadedFile: () => Promise.resolve(),
    invalidateMessages: () => {},
    invalidateChats: () => {},
    sentMessagePayload: (_sent, chatMid, text) => ({ chatMid, text }),
    touchChatPreviewFromMessage: () => {},
    emitEvent: () => {},
    ok: (_id, payload) => {
      result = payload;
      failure = null;
    },
    fail: (_id, error) => {
      failure = error;
    },
    ...overrides,
  };
  return {
    runtime,
    getResult: () => result,
    getFailure: () => failure,
  };
}

Deno.test("sharing tiny FILEs keeps the target, original name and FILE type at the upload boundary", async () => {
  const directory = await Deno.makeTempDir();
  try {
    const client = new Client(
      new BaseClient({
        device: "ANDROIDSECONDARY",
        fetch: () => {
          throw new Error("Network forbidden in file sharing test");
        },
      }),
    );
    const uploads: {
      chat: string;
      type: string;
      name: string;
      bytes: number[];
    }[] = [];
    Object.defineProperty(client.base.obs, "uploadObjTalk", {
      value: async (
        chat: string,
        type: string,
        blob: Blob,
        _unused: unknown,
        name: string,
      ) => {
        uploads.push({
          chat,
          type,
          name,
          bytes: Array.from(new Uint8Array(await blob.arrayBuffer())),
        });
        return { objId: "sent-file" };
      },
    });
    const { runtime, getResult, getFailure } = makeRuntime(client, directory);
    const source = join(directory, "123-cached.bin");
    const bytes = new TextEncoder().encode("OK");
    await Deno.writeFile(source, bytes);
    const media = createOutgoingMedia(runtime);
    await media.sendMedia(
      1,
      "r-target",
      source,
      "file",
      undefined,
      "รายงาน.png",
    );
    assertEquals(getFailure(), null);
    assertEquals(uploads, [{
      chat: "r-target",
      type: "file",
      name: "รายงาน.png",
      bytes: [79, 75],
    }]);
    const result = getResult();
    assertEquals(
      result && typeof result === "object" && "message" in result
        ? result.message
        : null,
      {
        chatMid: "r-target",
        text: "รายงาน.png",
        id: "sent-file",
        contentType: "FILE",
        imagePath: null,
        audioPath: null,
        fileName: "รายงาน.png",
        fileSize: 2,
        filePath: join(directory, "sent-file.123-cached.bin"),
        durationMs: null,
        needsMedia: false,
      },
    );
    await media.sendMedia(2, "r-target", source, "image");
    assertEquals(getFailure(), "file_too_small");
    assertEquals(uploads.length, 1);
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});

Deno.test("sending .xlsx to a known Official Account u-mid uses plain uploadObjTalk without E2EE", async () => {
  const directory = await Deno.makeTempDir();
  try {
    const client = new Client(
      new BaseClient({
        device: "ANDROIDSECONDARY",
        fetch: () => {
          throw new Error("Network forbidden in OA file upload test");
        },
      }),
    );
    let e2eeCalls = 0;
    Object.defineProperty(client.base.e2ee, "encryptE2EEMessage", {
      value: () => {
        e2eeCalls += 1;
        return Promise.reject(new Error("E2EE must not run for known OA"));
      },
    });
    const uploads: {
      chat: string;
      type: string;
      name: string;
      mime: string;
    }[] = [];
    Object.defineProperty(client.base.obs, "uploadObjTalk", {
      value: (
        chat: string,
        type: string,
        blob: Blob,
        _oid: unknown,
        name: string,
      ) => {
        uploads.push({ chat, type, name, mime: blob.type });
        return Promise.resolve({ objId: "oa-xlsx-1" });
      },
    });
    const oaMid = `u${"a".repeat(32)}`;
    const { runtime, getResult, getFailure } = makeRuntime(client, directory, {
      isOfficialAccount: (mid) => mid === oaMid,
    });
    const source = join(directory, "draft-report.xlsx");
    await Deno.writeFile(source, new TextEncoder().encode("PK\x03\x04xlsx"));
    const media = createOutgoingMedia(runtime);
    await media.sendMedia(1, oaMid, source, "file", undefined, "รายงาน.xlsx");
    assertEquals(getFailure(), null);
    assertEquals(e2eeCalls, 0);
    assertEquals(uploads, [{
      chat: oaMid,
      type: "file",
      name: "รายงาน.xlsx",
      mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    }]);
    const result = getResult() as { message: { id: string; fileName: string } };
    assertEquals(result.message.id, "oa-xlsx-1");
    assertEquals(result.message.fileName, "รายงาน.xlsx");
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});

Deno.test("uncached Official Account u-mid falls back to uploadObjTalk when E2EE throws Not support E2EE", async () => {
  const directory = await Deno.makeTempDir();
  try {
    const client = new Client(
      new BaseClient({
        device: "ANDROIDSECONDARY",
        fetch: () => {
          throw new Error("Network forbidden in OA fallback test");
        },
      }),
    );
    const oaMid = `u${"b".repeat(32)}`;
    let encryptedObsUploads = 0;
    let uploadMediaByE2EECalls = 0;
    Object.defineProperty(client.base.e2ee, "encryptByKeyMaterial", {
      value: () =>
        Promise.resolve({
          keyMaterial: "a2V5",
          encryptedData: Buffer.from("cipher"),
        }),
    });
    Object.defineProperty(client.base.e2ee, "encryptE2EEMessage", {
      value: () => Promise.reject(new InternalError("Not support E2EE", oaMid)),
    });
    Object.defineProperty(client.base.obs, "uploadObjectForService", {
      value: () => {
        encryptedObsUploads += 1;
        return Promise.resolve({ objId: "wasted" });
      },
    });
    Object.defineProperty(client.base.obs, "uploadMediaByE2EE", {
      value: () => {
        uploadMediaByE2EECalls += 1;
        return Promise.reject(
          new Error("must not retry E2EE after Not support E2EE"),
        );
      },
    });
    const plainUploads: { chat: string; type: string; name: string }[] = [];
    Object.defineProperty(client.base.obs, "uploadObjTalk", {
      value: (
        chat: string,
        type: string,
        _blob: Blob,
        _oid: unknown,
        name: string,
      ) => {
        plainUploads.push({ chat, type, name });
        return Promise.resolve({ objId: "oa-fallback-2" });
      },
    });
    const { runtime, getResult, getFailure } = makeRuntime(client, directory);
    const source = join(directory, "sheet.xlsx");
    await Deno.writeFile(source, new TextEncoder().encode("PK\x03\x04sheet"));
    await createOutgoingMedia(runtime).sendMedia(
      1,
      oaMid,
      source,
      "file",
      undefined,
      "sheet.xlsx",
    );
    assertEquals(getFailure(), null);
    assertEquals(encryptedObsUploads, 0);
    assertEquals(uploadMediaByE2EECalls, 0);
    assertEquals(plainUploads, [{
      chat: oaMid,
      type: "file",
      name: "sheet.xlsx",
    }]);
    const result = getResult() as { message: { id: string } };
    assertEquals(result.message.id, "oa-fallback-2");
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});

Deno.test("E2EE FILE send omits plaintext FILE_NAME metadata and does not downgrade on generic errors", async () => {
  const directory = await Deno.makeTempDir();
  try {
    const client = new Client(
      new BaseClient({
        device: "ANDROIDSECONDARY",
        fetch: () => {
          throw new Error("Network forbidden in E2EE file test");
        },
      }),
    );
    const userMid = `u${"c".repeat(32)}`;
    const sentPayloads: Record<string, unknown>[] = [];
    const encryptedDataPayloads: unknown[] = [];
    let plainUploadCalls = 0;
    Object.defineProperty(client.base.e2ee, "encryptByKeyMaterial", {
      value: () =>
        Promise.resolve({
          keyMaterial: "a2V5",
          encryptedData: Buffer.from("encrypted-xlsx"),
        }),
    });
    Object.defineProperty(client.base.e2ee, "encryptE2EEMessage", {
      configurable: true,
      value: (_to: string, data: unknown) => {
        encryptedDataPayloads.push(data);
        return Promise.resolve([Buffer.from("chunk")]);
      },
    });
    Object.defineProperty(client.base.obs, "uploadObjectForService", {
      value: () => Promise.resolve({ objId: "obs-oid-9" }),
    });
    Object.defineProperty(client.base.obs, "uploadObjTalk", {
      value: () => {
        plainUploadCalls += 1;
        return Promise.resolve({ objId: "should-not-happen" });
      },
    });
    Object.defineProperty(client.base.talk, "sendMessage", {
      value: (opts: Record<string, unknown>) => {
        sentPayloads.push(opts);
        return Promise.resolve({
          id: "e2ee-msg-9",
          createdTime: 1700000000000,
        });
      },
    });
    const { runtime, getResult, getFailure } = makeRuntime(client, directory);
    const source = join(directory, "budget.xlsx");
    await Deno.writeFile(source, new TextEncoder().encode("PK\x03\x04budget"));
    await createOutgoingMedia(runtime).sendMedia(
      1,
      userMid,
      source,
      "file",
      undefined,
      "budget.xlsx",
    );
    assertEquals(getFailure(), null);
    assertEquals(plainUploadCalls, 0);
    assertEquals(encryptedDataPayloads, [{
      keyMaterial: "a2V5",
      fileName: "budget.xlsx",
    }]);
    assertEquals(sentPayloads.length, 1);
    const meta = sentPayloads[0].contentMetadata as Record<string, string>;
    assertEquals("FILE_NAME" in meta, false);
    assertEquals(meta.SID, "emf");
    assertEquals(meta.OID, "obs-oid-9");
    assertEquals(meta.e2eeVersion, "2");
    assertEquals(
      (getResult() as { message: { id: string } }).message.id,
      "e2ee-msg-9",
    );

    // Generic encryption error must fail without downgrading an E2EE peer to plaintext.
    Object.defineProperty(client.base.e2ee, "encryptE2EEMessage", {
      value: () => Promise.reject(new Error("transient_crypto_error")),
    });
    Object.defineProperty(client.base.obs, "uploadMediaByE2EE", {
      value: () => Promise.reject(new Error("transient_crypto_error")),
    });
    await createOutgoingMedia(runtime).sendMedia(
      2,
      userMid,
      source,
      "file",
      undefined,
      "budget.xlsx",
    );
    assertEquals(plainUploadCalls, 0);
    assertEquals(getFailure(), "transient_crypto_error");
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});

Deno.test("plain uploadObjTalk failure with empty objId reports error instead of succeeding", async () => {
  const directory = await Deno.makeTempDir();
  try {
    const client = new Client(
      new BaseClient({
        device: "ANDROIDSECONDARY",
        fetch: () => {
          throw new Error("Network forbidden in empty objId test");
        },
      }),
    );
    const oaMid = `u${"d".repeat(32)}`;
    Object.defineProperty(client.base.obs, "uploadObjTalk", {
      value: () =>
        Promise.resolve({
          objId: "",
          objHash: "",
          headers: new Headers({ "x-obs-err": "403_FORBIDDEN" }),
        }),
    });
    const { runtime, getFailure } = makeRuntime(client, directory, {
      isOfficialAccount: (mid) => mid === oaMid,
    });
    const source = join(directory, "report.xlsx");
    await Deno.writeFile(source, new TextEncoder().encode("PK\x03\x04"));
    await createOutgoingMedia(runtime).sendMedia(
      1,
      oaMid,
      source,
      "file",
      undefined,
      "report.xlsx",
    );
    assertStringIncludes(getFailure() ?? "", "obs_upload_failed");
    assertStringIncludes(getFailure() ?? "", "403_FORBIDDEN");
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});
