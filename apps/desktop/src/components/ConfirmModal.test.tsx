import { fireEvent, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/test/testUtils";
import { ConfirmModal } from "./ConfirmModal";

describe("ConfirmModal", () => {
  it("renders accessible dialog, invokes onConfirm/onCancel, and closes on Escape or backdrop", () => {
    const onConfirm = vi.fn();
    const onCancel = vi.fn();

    const { rerender } = renderWithProviders(
      <ConfirmModal
        isOpen={false}
        title="Delete Item"
        description="Are you sure?"
        onConfirm={onConfirm}
        onCancel={onCancel}
      />,
    );
    expect(screen.queryByRole("dialog")).toBeNull();

    rerender(
      <ConfirmModal
        isOpen
        title="Delete Item"
        description="Are you sure?"
        onConfirm={onConfirm}
        onCancel={onCancel}
      />,
    );

    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveTextContent("Delete Item");
    expect(dialog).toHaveTextContent("Are you sure?");

    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    expect(onCancel).toHaveBeenCalledTimes(1);

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onCancel).toHaveBeenCalledTimes(2);

    fireEvent.click(screen.getByTestId("confirm-modal-backdrop"));
    expect(onCancel).toHaveBeenCalledTimes(3);

    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    expect(onConfirm).toHaveBeenCalledTimes(1);

    // While pending, buttons are disabled and Escape/backdrop do not cancel
    rerender(
      <ConfirmModal
        isOpen
        title="Delete Item"
        description="Are you sure?"
        isPending
        onConfirm={onConfirm}
        onCancel={onCancel}
      />,
    );
    expect(screen.getByTestId("confirm-modal-cancel")).toBeDisabled();
    expect(screen.getByTestId("confirm-modal-confirm")).toBeDisabled();
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.click(screen.getByTestId("confirm-modal-backdrop"));
    expect(onCancel).toHaveBeenCalledTimes(3);
  });
});
