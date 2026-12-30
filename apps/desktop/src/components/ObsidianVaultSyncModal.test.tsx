import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { renderWithProviders } from "@/test/testUtils";
import { ObsidianVaultSyncModal } from "./ObsidianVaultSyncModal";

afterEach(() => clearMocks());

it("syncs only selected notes locally even if the old vision preference was enabled", async () => {
  const requests: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "settings_get") return { obsidianVaultPath: "vault" };
    if (cmd === "obsidian_vault_list_notes")
      return [{ title: "test", relativePath: "test.md", needsUpdate: true }];
    if (cmd === "obsidian_vault_sync_notes") {
      requests.push(args);
      return { items: [], imported: 1, updated: 0, skipped: 0, failed: 0 };
    }
  });
  renderWithProviders(
    <ObsidianVaultSyncModal isOpen onClose={() => {}} courseId="c1" enableVision />,
  );
  await screen.findByTestId("obsidian-sync-note-row");
  fireEvent.click(screen.getByTestId("obsidian-sync-select-all"));
  fireEvent.click(screen.getByTestId("obsidian-sync-submit-btn"));
  await waitFor(() =>
    expect(requests).toEqual([
      {
        req: {
          courseId: "c1",
          vaultPath: "vault",
          relativePaths: ["test.md"],
          enableVision: false,
        },
      },
    ]),
  );
});
