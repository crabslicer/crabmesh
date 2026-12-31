/** A ZIP with one file in it, not compressed. */
export function zip(name: string, content: Uint8Array): Uint8Array<ArrayBuffer> {
  const title = new TextEncoder().encode(name);
  const u16 = (...values: number[]) => values.flatMap((v) => [v & 255, (v >> 8) & 255]);
  const u32 = (...values: number[]) => values.flatMap((v) => u16(v & 0xffff, v >>> 16));

  const common = [...u16(20, 0, 0, 0, 0), ...u32(crc32(content), content.length, content.length, title.length)];
  const header = [...u32(0x04034b50), ...common, ...title];
  const directory = [...u32(0x02014b50), ...u16(20), ...common, ...new Array<number>(14).fill(0), ...title];
  const start = header.length + content.length;
  const end = [...u32(0x06054b50, 0), ...u16(1, 1), ...u32(directory.length, start), ...u16(0)];

  const file = new Uint8Array(start + directory.length + end.length);
  file.set(header);
  file.set(content, header.length);
  file.set([...directory, ...end], start);

  return file;
}

function crc32(bytes: Uint8Array): number {
  let crc = -1;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }

  return ~crc >>> 0;
}
