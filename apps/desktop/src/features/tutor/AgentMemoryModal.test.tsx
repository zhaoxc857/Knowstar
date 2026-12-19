import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type {
  AgentMemoryListFilter,
  AgentMemoryRecord,
  AgentMemoryUpsertInput,
  AgentSessionSendInput,
  AgentSessionSnapshot,
} from "@/lib/agentIpc";
import { renderWithProviders } from "@/test/testUtils";
import { AgentMemoryModal } from "@/components/AgentMemoryModal";
import { SpecializedAgentModal } from "./SpecializedAgentModal";

describe("AgentMemoryModal & SpecializedAgentModal Epistemic/Memory Integration", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    vi.restoreAllMocks();
    await i18n.changeLanguage("en-US");
  });

  it("filters by scope/category, creates & edits memories, toggles pin, deletes, and clears unpinned entries", async () => {
    await i18n.changeLanguage("en-US");

    let memories: AgentMemoryRecord[] = [
      {
        id: "mem_1",
        scopeKind: "research_project",
        scopeId: "proj_1",
        category: "hypothesis",
        memoryKey: "h1_sparse_routing",
        content: "Block-sparse routing cuts 128K prefill latency by >=30%.",
        sourceAgentId: "research-design-advisor",
        confidence: 0.9,
        pinned: true,
        accessCount: 4,
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
      {
        id: "mem_2",
        scopeKind: "research_project",
        scopeId: "proj_1",
        category: "dataset_spec",
        memoryKey: "ds_cutoff_2025",
        content: "Exclude repositories modified before 2025-10-01.",
        sourceAgentId: "dataset-architect",
        confidence: 0.85,
        pinned: false,
        accessCount: 1,
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    const listFilters: Array<AgentMemoryListFilter | null> = [];
    const clearArgs: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "agent_memories_list") {
        const filter = ((args as { filter?: AgentMemoryListFilter | null })?.filter ?? null);
        listFilters.push(filter);
        return memories.filter((m) => {
          if (filter?.pinnedOnly && !m.pinned) return false;
          if (filter?.scopeKind === "global") return m.scopeKind === "global";
          if (filter?.scopeKind) {
            const matchScope =
              m.scopeKind === filter.scopeKind &&
              (!filter.scopeId || m.scopeId === filter.scopeId);
            const matchGlobal = Boolean(filter.includeGlobal && m.scopeKind === "global");
            return matchScope || matchGlobal;
          }
          return true;
        });
      }
      if (cmd === "agent_memory_upsert") {
        const { input } = args as { input: AgentMemoryUpsertInput };
        const existingIdx = memories.findIndex(
          (m) =>
            m.id === input.id ||
            (m.scopeKind === input.scopeKind &&
              m.scopeId === (input.scopeId ?? "") &&
              m.memoryKey === input.memoryKey),
        );
        const record: AgentMemoryRecord = {
          id: input.id ?? `mem_${memories.length + 1}`,
          scopeKind: input.scopeKind,
          scopeId: input.scopeKind === "global" ? "" : (input.scopeId ?? ""),
          category: input.category,
          memoryKey: input.memoryKey,
          content: input.content,
          sourceAgentId: input.sourceAgentId ?? null,
          confidence: input.confidence ?? 0.85,
          pinned: Boolean(input.pinned),
          accessCount: existingIdx >= 0 ? memories[existingIdx].accessCount : 0,
          createdAt: 1700000000000,
          updatedAt: 1700000002000,
        };
        if (existingIdx >= 0) {
          memories = memories.map((m, idx) => (idx === existingIdx ? record : m));
        } else {
          memories = [record, ...memories];
        }
        return record;
      }
      if (cmd === "agent_memory_delete") {
        const { id } = args as { id: string };
        memories = memories.filter((m) => m.id !== id);
        return true;
      }
      if (cmd === "agent_memories_clear") {
        clearArgs.push(args as Record<string, unknown>);
        const before = memories.length;
        memories = memories.filter((m) => m.pinned);
        return before - memories.length;
      }
      return undefined;
    });

    renderWithProviders(
      <AgentMemoryModal
        isOpen
        onClose={vi.fn()}
        defaultScopeKind="research_project"
        defaultScopeId="proj_1"
        scopeTitle="Attention Study"
      />,
    );

    expect(await screen.findByTestId("agent-memory-modal")).toBeInTheDocument();
    expect(await screen.findByTestId("memory-row-mem_1")).toBeInTheDocument();
    expect(screen.getByTestId("memory-row-mem_2")).toBeInTheDocument();
    expect(listFilters[0]?.scopeKind).toBe("research_project");
    expect(listFilters[0]?.includeGlobal).toBe(true);

    // Filter by category badge: dataset_spec hides hypothesis mem_1
    fireEvent.click(screen.getByTestId("memory-category-filter-dataset_spec"));
    expect(screen.queryByTestId("memory-row-mem_1")).not.toBeInTheDocument();
    expect(screen.getByTestId("memory-row-mem_2")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("memory-category-filter-all"));

    // Create a new finding memory
    fireEvent.click(screen.getByTestId("memory-new-btn"));
    fireEvent.change(screen.getByTestId("memory-category-select"), {
      target: { value: "finding" },
    });
    fireEvent.change(screen.getByTestId("memory-key-input"), {
      target: { value: "finding_hopper_warp" },
    });
    fireEvent.change(screen.getByTestId("memory-content-input"), {
      target: { value: "Warp specialization removes barrier stalls above 32K tokens." },
    });
    fireEvent.click(screen.getByTestId("memory-save-btn"));

    expect(await screen.findByText("Agent memory saved.")).toBeInTheDocument();
    expect(screen.getByText("finding_hopper_warp")).toBeInTheDocument();

    // Toggle pin on mem_2 -> becomes pinned
    fireEvent.click(screen.getByTestId("memory-pin-btn-mem_2"));
    expect(await screen.findByTestId("memory-pinned-badge-mem_2")).toBeInTheDocument();

    // Clear unpinned memories via ConfirmModal -> removes unpinned finding_hopper_warp while keeping pinned mem_1 & mem_2
    fireEvent.click(screen.getByTestId("memory-clear-unpinned-btn"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));

    await waitFor(() => expect(clearArgs).toHaveLength(1));
    expect(clearArgs[0]?.keepPinned).toBe(true);
    await waitFor(() =>
      expect(screen.queryByText("finding_hopper_warp")).not.toBeInTheDocument(),
    );
    expect(screen.getByTestId("memory-row-mem_1")).toBeInTheDocument();
    expect(screen.getByTestId("memory-row-mem_2")).toBeInTheDocument();

    // Delete mem_2 explicitly via ConfirmModal confirmation
    fireEvent.click(screen.getByTestId("memory-delete-btn-mem_2"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("memory-row-mem_2")).not.toBeInTheDocument(),
    );
  });

  it("blocks unpinned clear when scoped ID is empty or only global unpinned memories exist, renders course/project selectors, and surfaces query errors", async () => {
    await i18n.changeLanguage("en-US");

    const globalUnpinned: AgentMemoryRecord = {
      id: "mem_global_1",
      scopeKind: "global",
      scopeId: "",
      category: "preference",
      memoryKey: "pref_concise",
      content: "Keep derivations concise.",
      sourceAgentId: null,
      confidence: 0.9,
      pinned: false,
      accessCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    const coursePinned: AgentMemoryRecord = {
      id: "mem_course_pinned",
      scopeKind: "course",
      scopeId: "c_alg",
      category: "weakness_profile",
      memoryKey: "wp_dp",
      content: "Struggles with DP state transitions.",
      sourceAgentId: null,
      confidence: 0.88,
      pinned: true,
      accessCount: 2,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    let shouldFailList = false;

    mockIPC((cmd) => {
      if (cmd === "course_list") {
        return [
          {
            id: "c_alg",
            title: "Algorithms 101",
            description: null,
            isImplicit: false,
            materialCount: 1,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "research_project_list") {
        return [
          {
            id: "rp_sparse",
            title: "Sparse Routing Study",
            description: null,
            paperCount: 3,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "agent_memories_list") {
        if (shouldFailList) {
          throw { code: "db", message: "ledger offline" };
        }
        return [coursePinned, globalUnpinned];
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<AgentMemoryModal isOpen onClose={vi.fn()} />);
    expect(await screen.findByTestId("agent-memory-modal")).toBeInTheDocument();

    // Switch to Course scope with empty scopeId -> Clear Unpinned MUST be disabled to prevent scopeId=null wipe
    fireEvent.click(screen.getByTestId("memory-scope-tab-course"));
    await waitFor(() =>
      expect(screen.getByTestId("memory-scope-id-filter").tagName).toBe("SELECT"),
    );
    const scopeSelect = screen.getByTestId("memory-scope-id-filter") as HTMLSelectElement;
    await waitFor(() =>
      expect(screen.getByRole("option", { name: "Algorithms 101" })).toBeInTheDocument(),
    );
    expect(scopeSelect.value).toBe("");
    expect(screen.getByTestId("memory-clear-unpinned-btn")).toBeDisabled();

    // Select c_alg -> only coursePinned belongs to c_alg (globalUnpinned is mixed in via includeGlobal), so Clear Unpinned stays disabled!
    fireEvent.change(scopeSelect, { target: { value: "c_alg" } });
    await screen.findByTestId("memory-row-mem_course_pinned");
    expect(screen.getByTestId("memory-row-mem_global_1")).toBeInTheDocument();
    expect(screen.getByTestId("memory-clear-unpinned-btn")).toBeDisabled();

    // Switch to Research Project scope -> dropdown populates from research_project_list & clears previous course ID
    fireEvent.click(screen.getByTestId("memory-scope-tab-research_project"));
    await waitFor(() =>
      expect(screen.getByRole("option", { name: "Sparse Routing Study" })).toBeInTheDocument(),
    );
    const projSelect = screen.getByTestId("memory-scope-id-filter") as HTMLSelectElement;
    expect(projSelect.value).toBe("");
    expect(screen.getByTestId("memory-clear-unpinned-btn")).toBeDisabled();
    unmount();

    // Verify query error banner renders cleanly
    shouldFailList = true;
    renderWithProviders(<AgentMemoryModal isOpen onClose={vi.fn()} />);
    expect(await screen.findByTestId("memory-query-error")).toHaveTextContent("ledger offline");
  });

  it("SpecializedAgentModal exposes EpistemicMode switcher & scoped AgentMemoryModal without resetting active session", async () => {
    await i18n.changeLanguage("en-US");

    let startCount = 0;
    const sendInputs: AgentSessionSendInput[] = [];
    const baseSnapshot: AgentSessionSnapshot = {
      session: {
        id: "sess_ep_1",
        title: "Socratic Session",
        scopeType: "course",
        scopeId: "course_42",
        materialId: null,
        kpId: "kp_1",
        mistakeId: null,
        artifactId: null,
        providerId: null,
        modelId: null,
        createdAt: "2026-01-01T00:00:00.000Z",
        updatedAt: "2026-01-01T00:00:00.000Z",
      },
      agentId: "socratic-coach",
      agentName: "Socratic Coach",
      messages: [
        {
          id: "m_1",
          sessionId: "sess_ep_1",
          role: "assistant",
          content: "What invariant holds here?",
          citations: [],
          citationsJson: "[]",
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 10,
          createdAt: "2026-01-01T00:00:01.000Z",
        },
      ],
      phase: "diagnose",
      phaseTitle: "Diagnose",
      hintLevel: 1,
      maxHintLevel: 4,
      turnCount: 1,
      completed: false,
      revealUnlocked: false,
      canUnlockReveal: false,
      toolEvents: [],
      summary: null,
    };

    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        startCount += 1;
        return baseSnapshot;
      }
      if (cmd === "agent_session_send") {
        const { input } = args as { input: AgentSessionSendInput };
        sendInputs.push(input);
        return { ...baseSnapshot, turnCount: 2 };
      }
      if (cmd === "agent_memories_list") return [];
      return undefined;
    });

    renderWithProviders(
      <SpecializedAgentModal
        isOpen
        onClose={vi.fn()}
        agentId="socratic-coach"
        scopeKind="course"
        scopeId="course_42"
      />,
    );

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    expect(startCount).toBe(1);

    // Switch to Grounded track mid-session -> does NOT re-trigger startSession, forwards epistemicMode on next send
    fireEvent.click(screen.getByTestId("epistemic-mode-grounded"));
    expect(startCount).toBe(1);

    fireEvent.change(screen.getByTestId("agent-modal-input"), {
      target: { value: "Rank-nullity theorem applies." },
    });
    fireEvent.click(screen.getByTestId("agent-modal-send-btn"));
    await waitFor(() => expect(sendInputs).toHaveLength(1));
    expect(sendInputs[0]?.epistemicMode).toBe("grounded");

    // Open Scoped Memory modal from header
    fireEvent.click(screen.getByTestId("agent-memory-trigger-btn"));
    expect(await screen.findByTestId("agent-memory-modal")).toBeInTheDocument();
  });
});
