// The confirmation of a media delete (WP-0354 K10). Network storage has no Recycle Bin, so the
// files there are deleted for good; local files keep the chosen method.

const files = (count: number) => `${count} selected media file${count === 1 ? "" : "s"}`;

export function libraryDeleteQuestion(total: number, network: number, permanent: boolean): string {
  const local = total - network;
  const kept = "VoxVulgi keeps the metadata and never downloads them again by itself.";
  if (permanent) {
    const where = network > 0 ? ` ${network} of them ${network === 1 ? "is" : "are"} on network storage and ${network === 1 ? "is" : "are"} deleted there.` : "";
    return `Permanently delete ${files(total)}? They cannot be restored from the Recycle Bin.${where} ${kept}`;
  }
  if (network === 0) {
    return `Move ${files(total)} to the OS Recycle Bin? They keep using storage until the Recycle Bin is emptied. ${kept}`;
  }
  const there = `${network === 1 ? "It is" : "They are"} on network storage, which has no Recycle Bin, and ${network === 1 ? "is" : "are"} deleted there for good.`;
  if (local === 0) {
    return `Permanently delete ${files(network)}? ${there} ${kept}`;
  }
  return `Move ${local} selected local file${local === 1 ? "" : "s"} to the OS Recycle Bin and permanently delete ${network} on network storage? Network storage has no Recycle Bin: ${network === 1 ? "that file is" : "those files are"} deleted there for good. ${kept}`;
}
