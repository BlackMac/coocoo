// The icon of a file, by its extension.

import { File, FileArchive, FileBox, FileCode, FileHeadphone, FileImage, FilePlay, FileSpreadsheet, FileText } from './icons';

const KINDS: [icon: typeof File, extensions: string][] = [
  [FileArchive, 'zip 7z rar tar gz tgz bz2 xz zst jar dmg iso deb rpm apk'],
  [FileSpreadsheet, 'csv tsv xls xlsx xlsm xlsb ods numbers parquet'],
  [FileText, 'md markdown txt log rtf pdf doc docx odt pages ppt pptx odp key epub tex'],
  [FileBox, 'stl glb gltf obj fbx 3mf step stp iges igs ply usd usdz blend dae f3d scad dwg dxf'],
  [FileCode, 'js mjs cjs ts tsx jsx svelte vue rs py go java kt swift c h cc cpp hpp cs rb php sh bash zsh ps1 lua sql html htm css scss json jsonl yaml yml toml xml ini ipynb'],
  [FileHeadphone, 'mp3 wav m4a aac flac ogg opus aiff'],
  [FilePlay, 'mp4 mov mkv webm avi m4v mpg mpeg'],
  [FileImage, 'png jpg jpeg gif webp heic heif avif tif tiff bmp svg psd ico ai eps raw dng cr2 nef'],
];
const ICONS = new Map(KINDS.flatMap(([icon, extensions]) => extensions.split(' ').map((ext) => [ext, icon])));

export const fileIcon = (name: string): typeof File => ICONS.get(name.slice(name.lastIndexOf('.') + 1).toLowerCase()) ?? File;
