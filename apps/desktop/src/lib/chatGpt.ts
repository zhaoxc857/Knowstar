import type { ProviderView } from "./ipc";

export function canUseChatGptPlan(account: ProviderView) {
  return Boolean(account.hasKey && account.chatgpt?.connected && account.chatgpt.planEnabled);
}

export function chatGptLabel(account: ProviderView) {
  const label = account.name.startsWith("ChatGPT") ? account.name : "ChatGPT · " + account.name;
  const email = account.chatgpt?.email;
  return email && !label.includes(email) ? label + " · " + email : label;
}
