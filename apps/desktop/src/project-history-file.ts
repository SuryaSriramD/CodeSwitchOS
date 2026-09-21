import type { HistoryInputFormat } from "@codeswitchos/shared";

export const HISTORY_INPUT_BYTES = 4_194_304;
export const HISTORY_SOURCE_BYTES = 1_048_576;
export const utf8Bytes = (value: string) => new TextEncoder().encode(value).byteLength;
export function historyFileName(value: unknown): value is string {
  return typeof value === "string" && utf8Bytes(value) > 0 && utf8Bytes(value) <= 256 && !/[\u0000-\u001f\u007f-\u009f/\\]/.test(value);
}

/** Reads only the File explicitly chosen in this form, bounded before allocation. */
export async function readSelectedHistoryFile(file: Pick<File, "name" | "size" | "arrayBuffer">, format: HistoryInputFormat): Promise<string> {
  const cap = format === "text" ? HISTORY_SOURCE_BYTES : HISTORY_INPUT_BYTES;
  if (!historyFileName(file.name) || !Number.isSafeInteger(file.size) || file.size < 0 || file.size > cap) {
    throw new Error(format === "text" ? "Choose a UTF-8 text file up to 1 MiB with a plain file name." : "Choose a CodeSwitchOS history export up to 4 MiB with a plain file name.");
  }
  const bytes = await file.arrayBuffer();
  if (bytes.byteLength !== file.size || bytes.byteLength > cap) throw new Error("The selected file changed while it was read. Choose it again.");
  let text: string;
  try { text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes); }
  catch { throw new Error("The selected file is not valid UTF-8 text."); }
  // Preserve the selected bytes exactly, including any BOM. The native codec
  // determines which input format/content is accepted and what is screened.
  if (utf8Bytes(text) !== bytes.byteLength) throw new Error("The selected file could not be read exactly.");
  return text;
}
