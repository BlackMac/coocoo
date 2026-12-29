// Images picked, pasted or dropped by the user (messages, card editor), read as base64.

import type { ImageInput } from './protocol';

export interface PickedImage {
  /** File name; pasted screenshots have a generic one. */
  name: string;
  image: ImageInput;
}

/** What models can look at. Others (HEIC, TIFF, SVG, PSD…) are files like any other. */
export const MODEL_IMAGES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];

export const isModelImage = (file: File) => MODEL_IMAGES.includes(file.type) && file.size > 0;

/** Reads an image file; `undefined` when it cannot be read. */
export function readImage(file: File): Promise<PickedImage | undefined> {
  return new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve({ name: file.name || 'pasted image', image: { mimeType: file.type, data: url.slice(url.indexOf(',') + 1) } });
    };
    reader.onerror = () => resolve(undefined);
    reader.readAsDataURL(file);
  });
}

/** Size of base64 data in bytes. */
export const base64Bytes = (data: string) => Math.floor((data.length * 3) / 4) - (data.endsWith('==') ? 2 : data.endsWith('=') ? 1 : 0);
