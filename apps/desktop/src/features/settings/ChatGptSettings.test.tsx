import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { api, type AppSettings, type ProviderView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { ModelSettings } from "./ModelSettings";

const account: ProviderView = {
  id: "chat-one",
  kind: "chatgpt",
  name: "ChatGPT",
  hasKey: true,
  baseUrl: "https://example.invalid/hidden-endpoint",
  chatgpt: { email: "reader@example.org", connected: true, planEnabled: true },
  models: [
    { id: "model::a", displayName: "Model A", caps: { vision: true, reasoning: true, tools: true, json: true } },
    { id: "model-b", displayName: "Model B", caps: { vision: false, reasoning: false, tools: false, json: true } },
  ],
};

function setup(initial: ProviderView[], patch: Partial<AppSettings> = {}) {
  let settings: AppSettings = { uiLang: "zh-CN", outputLang: null, theme: "system", roles: {}, ...patch };
  const providers = vi.spyOn(api, "providersList").mockResolvedValue(initial);
  vi.spyOn(api, "settingsGet").mockImplementation(async () => settings);
  const save = vi.spyOn(api, "settingsSet").mockImplementation(async (next) => {
    settings = next;
  });
  vi.spyOn(api, "sidecarPing").mockResolvedValue({ version: "0.1", python: "3.12" });
  const login = vi.spyOn(api, "chatgptSignIn").mockResolvedValue(account);
  const view = renderWithProviders(<ModelSettings />);
  return { ...view, providers, login, save };
}

const button = (name: string) => screen.getByRole("button", { name });
const panel = () => within(screen.getByTestId("chatgpt-settings"));

describe("ChatGPT plan in model settings", () => {
  afterEach(async () => {
    cleanup();
    vi.restoreAllMocks();
    localStorage.removeItem("knowstar.chatgpt.planWelcomeSeen");
    await i18n.changeLanguage("zh-CN");
  });

  it("waits for an explicit choice and saves the model ID without changing other roles", async () => {
    const existing = { providerId: "other", model: "already-in-use" };
    const { login, save, unmount } = setup([], { roles: { main: existing, vision: existing }, roleFallbacks: { fast: existing } });
    await screen.findByLabelText("主模型");
    fireEvent.click(button("使用 ChatGPT 继续"));
    const welcome = await screen.findByRole("dialog", { name: "已启用 ChatGPT 套餐" });
    expect(login).toHaveBeenCalledWith();
    fireEvent.click(within(welcome).getByRole("button", { name: "知道了" }));
    const select = panel().getByLabelText("ChatGPT 模型");
    expect(select).toHaveDisplayValue("Model A");
    expect(screen.getByLabelText("主模型")).toHaveValue("other::already-in-use");
    expect(save).not.toHaveBeenCalled();
    fireEvent.change(select, { target: { value: "model-b" } });
    expect(save).not.toHaveBeenCalled();
    fireEvent.click(button("设为主模型"));
    await waitFor(() => expect(save).toHaveBeenCalledWith(expect.objectContaining({
      roles: { main: { providerId: account.id, model: "model-b" }, vision: existing },
      roleFallbacks: { fast: existing },
    })));
    expect(screen.getByLabelText("主模型")).toHaveDisplayValue("Model B");
    expect(screen.getByLabelText("主模型备用模型")).toBeDisabled();
    expect(screen.getByLabelText("识图模型备用模型")).toBeEnabled();
    expect(panel().getByText("正在使用 ChatGPT 套餐")).toBeInTheDocument();
    fireEvent.click(button("重新连接"));
    await waitFor(() => expect(login).toHaveBeenLastCalledWith(account.id));
    await waitFor(() => expect(button("重新连接")).toBeEnabled());
    expect(screen.queryByRole("dialog")).toBeNull();
    unmount();
    setup([account]);
    fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
    await waitFor(() => expect(button("重新连接")).toBeEnabled());
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps pending browser authorization cancellable across a tab change", async () => {
    const { rerender, login, save } = setup([account]);
    await screen.findByText("reader@example.org");
    let reject!: (reason: unknown) => void;
    login.mockImplementation(() => new Promise((_, fail) => { reject = fail; }));
    const cancel = vi.spyOn(api, "chatgptCancelLogin").mockImplementation(async () => {
      reject({ code: "chatgpt_cancelled", message: "cancelled" });
    });
    fireEvent.click(button("使用 ChatGPT 继续"));
    await screen.findByText("请在浏览器中完成授权");
    rerender(<div />);
    rerender(<ModelSettings />);
    fireEvent.click(await screen.findByRole("button", { name: "取消" }));
    await waitFor(() => expect(cancel).toHaveBeenCalledOnce());
    expect(await screen.findByRole("button", { name: "使用 ChatGPT 继续" })).toBeEnabled();
    expect(panel().queryByRole("alert")).toBeNull();
    expect(screen.getByText("reader@example.org")).toBeInTheDocument();
    expect(save).not.toHaveBeenCalled();
  });

  it("keeps identity-only sign-ins out of all model choices until plan authorization succeeds", async () => {
    const { login, save } = setup([]);
    login.mockResolvedValueOnce({ ...account, hasKey: false, chatgpt: { ...account.chatgpt!, planEnabled: false } });
    fireEvent.click(button("使用 ChatGPT 继续"));
    await screen.findByText("已登录，套餐未授权");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByRole("option", { name: "Model A" })).toBeNull();
    expect(screen.queryByLabelText("ChatGPT 模型")).toBeNull();
    fireEvent.click(button("重新连接"));
    const welcome = await screen.findByRole("dialog", { name: "已启用 ChatGPT 套餐" });
    expect(login).toHaveBeenLastCalledWith(account.id);
    fireEvent.keyDown(welcome, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.change(screen.getByLabelText("快速模型"), { target: { value: "chat-one::model::a" } });
    await waitFor(() => expect(save).toHaveBeenCalledWith(expect.objectContaining({
      roles: { fast: { providerId: "chat-one", model: "model::a" } },
    })));
    expect(screen.getByLabelText("主模型备用模型")).not.toHaveTextContent("Model B");
    expect(screen.getByLabelText("快速模型备用模型")).toBeDisabled();
  });

  it("keeps key/URL editing, capability overrides, and manual model creation separate", async () => {
    const manage = vi.spyOn(api, "chatgptManageUsage").mockResolvedValue(undefined);
    setup([account]);
    await screen.findByText("reader@example.org");
    expect(screen.queryByText(account.baseUrl)).toBeNull();
    expect(screen.queryByLabelText("API Key")).toBeNull();
    expect(screen.queryByTitle("编辑")).toBeNull();
    expect(screen.queryByRole("button", { name: "添加模型" })).toBeNull();
    expect(panel().queryByRole("checkbox")).toBeNull();
    fireEvent.click(button("管理用量"));
    await waitFor(() => expect(manage).toHaveBeenCalledOnce());
    fireEvent.click(button("添加服务商"));
    expect(within(screen.getByLabelText("类型")).queryByRole("option", { name: "ChatGPT" })).toBeNull();
  });

  it("refreshes accounts on failed remote revocation and retains a disabled binding after sign-out", async () => {
    const { providers, save } = setup([account], { roles: { main: { providerId: account.id, model: "model-b" } } });
    await screen.findByText("reader@example.org");
    const logout = vi.spyOn(api, "chatgptSignOut").mockImplementation(async () => {
      providers.mockResolvedValue([{ ...account, hasKey: false, chatgpt: { ...account.chatgpt!, connected: false } }]);
      throw { code: "chatgpt_revoke_unconfirmed", message: "revoke in ChatGPT" };
    });
    fireEvent.click(button("退出登录"));
    await screen.findByText("已退出");
    expect(logout).toHaveBeenCalledWith(account.id);
    expect(await panel().findByRole("alert")).toHaveTextContent(i18n.t("errors.chatgpt_revoke_unconfirmed"));
    expect(panel().getByRole("alert")).not.toHaveTextContent("revoke in ChatGPT");
    expect(screen.getByLabelText("主模型")).toHaveValue("chat-one::model-b");
    expect(screen.getByRole("option", { name: /Model B.*暂不可用/ })).toBeDisabled();
    expect(screen.queryByRole("option", { name: "Model A" })).toBeNull();
    expect(save).not.toHaveBeenCalled();
    const remove = vi.spyOn(api, "providerDelete").mockImplementation(async () => {
      providers.mockResolvedValue([]);
      throw { code: "chatgpt_revoke_unconfirmed", message: "check access" };
    });
    fireEvent.click(button("删除账户"));
    expect(remove).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(panel().queryByText("reader@example.org")).toBeNull());
    expect(remove).toHaveBeenCalledWith(account.id);
    expect(await panel().findByRole("alert")).toHaveTextContent(i18n.t("errors.chatgpt_revoke_unconfirmed"));
    expect(panel().getByRole("alert")).not.toHaveTextContent("check access");
  });

  it("refreshes an empty model list and adds another account without replacing the previous one", async () => {
    await i18n.changeLanguage("en-US");
    const { login, save } = setup([{ ...account, models: [] }], { uiLang: "en-US" });
    const refresh = vi.spyOn(api, "providerFetchModels").mockResolvedValue(account.models);
    fireEvent.click(await screen.findByRole("button", { name: "Refresh models" }));
    expect(await screen.findByLabelText("ChatGPT model")).toHaveDisplayValue("Model A");
    expect(refresh).toHaveBeenCalledWith(account.id);
    login.mockResolvedValueOnce({ ...account, id: "chat-two", chatgpt: { ...account.chatgpt!, email: "two@example.org" } });
    fireEvent.click(button("Continue with ChatGPT"));
    await screen.findByText("two@example.org");
    expect(login).toHaveBeenCalledWith();
    expect(screen.getByText("reader@example.org")).toBeInTheDocument();
    expect(panel().getAllByRole("group")).toHaveLength(2);
    expect(save).not.toHaveBeenCalled();
  });

  it("distinguishes same-email workspaces and never replaces them on a failed reconnect", async () => {
    const first = { ...account, name: "ChatGPT · a1b2c3d4" };
    const second = { ...account, id: "chat-two", name: "ChatGPT · d4c3b2a1" };
    const { login, save } = setup([first, second]);
    login.mockRejectedValue({ code: "chatgpt_registration_missing", message: "internal details" });
    expect(await screen.findByText(first.name)).toBeVisible();
    expect(screen.getByText(second.name)).toBeVisible();
    const group = panel().getByRole("group", { name: /d4c3b2a1/ });
    fireEvent.click(within(group).getByRole("button", { name: "重新连接" }));
    expect(await panel().findByRole("alert")).toHaveTextContent(i18n.t("errors.chatgpt_registration_missing"));
    expect(login).toHaveBeenCalledWith(second.id);
    expect(panel().getAllByText("reader@example.org")).toHaveLength(2);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(save).not.toHaveBeenCalled();
  });

  it("offers a direct usage action after a limit error", async () => {
    setup([account]);
    vi.spyOn(api, "providerFetchModels").mockRejectedValue({ code: "chatgpt_limit", message: "untrusted text" });
    const manage = vi.spyOn(api, "chatgptManageUsage").mockResolvedValue(undefined);
    fireEvent.click(await screen.findByRole("button", { name: "刷新模型列表" }));
    const alert = await panel().findByRole("alert");
    expect(alert).toHaveTextContent(i18n.t("errors.chatgpt_limit"));
    fireEvent.click(within(alert).getByRole("button", { name: "管理用量" }));
    await waitFor(() => expect(manage).toHaveBeenCalledOnce());
  });
});
