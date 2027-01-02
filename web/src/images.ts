import type { Api } from "./api";

/** Images pasted or dropped into the composer, before they are sent. The server
 * checks them again by content; these checks give an immediate, clear message. */
export const MAX_IMAGES = 4;
export const MAX_IMAGE_BYTES = 5 * 1024 * 1024;
export const IMAGE_TYPES = [
  "image/png",
  "image/jpeg",
  "image/gif",
  "image/webp",
];

export type PendingImage = { media_type: string; data: string; url: string };

/** Why a file cannot be attached, or null when it can. */
export function imageProblem(
  file: { type: string; size: number },
  alreadyAttached: number,
): string | null {
  if (!IMAGE_TYPES.includes(file.type))
    return "Only PNG, JPEG, GIF and WebP images can be attached.";
  if (file.size > MAX_IMAGE_BYTES) return "Each image must be 5 MB or smaller.";
  if (alreadyAttached >= MAX_IMAGES)
    return "A message can carry at most 4 images.";
  return null;
}

/** The file's bytes as base64 (no data: prefix). */
export function readBase64(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result ?? "");
      resolve(result.slice(result.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

/** Reads the files that can be attached, and says why another one can't. */
export async function readImages(
  files: readonly File[],
  alreadyAttached: number,
): Promise<{ added: PendingImage[]; problem: string }> {
  const added: PendingImage[] = [];
  let problem = "";
  for (const file of files) {
    const wrong = imageProblem(file, alreadyAttached + added.length);
    if (wrong) {
      problem = wrong;
      continue;
    }
    try {
      added.push({
        media_type: file.type,
        data: await readBase64(file),
        url: URL.createObjectURL(file),
      });
    } catch {
      problem = "That image could not be read.";
    }
  }
  return { added, problem };
}

/** The images of a message that was sent, to be sent with another one. */
export const sentImages = (
  api: Api,
  sid: string,
  images: readonly { name: string; media_type: string }[],
): Promise<PendingImage[]> =>
  Promise.all(
    images.map(async ({ name, media_type }) => {
      const blob = await api.blob(attachment(sid, name));
      return {
        media_type,
        data: await readBase64(blob),
        url: URL.createObjectURL(blob),
      };
    }),
  );
export const attachment = (sid: string, name: string) =>
  `/api/sessions/${encodeURIComponent(sid)}/attachments/${encodeURIComponent(name)}`;
