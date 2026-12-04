/**
 * Thin wrapper over @tauri-apps/plugin-dialog for AutoCompare v2.
 * Returns the selected absolute path string, or null when cancelled or
 * running outside the native Tauri desktop shell.
 */
export async function browsePath(directory: boolean): Promise<string | null> {
  try {
    const mod = await import("@tauri-apps/plugin-dialog");
    const picked = await mod.open({ multiple: false, directory });
    return typeof picked === "string" && picked.length > 0 ? picked : null;
  } catch {
    return null;
  }
}

/**
 * Opens a native file dialog filtered to supported `VfsPluginRegistry` archives
 * and session snapshots (`.zip`, `.tar.gz`, `.tgz`, `.tar`, `.gz`, `.bcss`).
 */
export async function browseArchiveOrSnapshot(): Promise<string | null> {
  try {
    const mod = await import("@tauri-apps/plugin-dialog");
    const picked = await mod.open({
      multiple: false,
      directory: false,
      filters: [
        {
          name: "Archives & Snapshots (.zip, .tar.gz, .tgz, .tar, .bcss)",
          extensions: ["zip", "tar", "gz", "tgz", "bcss"],
        },
      ],
    });
    return typeof picked === "string" && picked.length > 0 ? picked : null;
  } catch {
    return null;
  }
}
