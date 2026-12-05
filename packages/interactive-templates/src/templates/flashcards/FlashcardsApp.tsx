import React, { useCallback, useEffect, useMemo, useState } from "react";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { FLASHCARDS_SAMPLE, type FlashcardItem, type FlashcardsData } from "./sampleData";

type Rating = "again" | "good" | "mastered";

function normalizeData(raw: FlashcardsData): FlashcardsData {
  const cards = Array.isArray(raw.cards) && raw.cards.length > 0 ? raw.cards : FLASHCARDS_SAMPLE.cards;
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : FLASHCARDS_SAMPLE.title,
    subtitle: typeof raw.subtitle === "string" ? raw.subtitle : FLASHCARDS_SAMPLE.subtitle,
    cards,
  };
}

function shuffleIndices(len: number): number[] {
  const arr = Array.from({ length: len }, (_, i) => i);
  for (let i = arr.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [arr[i], arr[j]] = [arr[j], arr[i]];
  }
  return arr;
}

export interface FlashcardsAppProps {
  initialData?: FlashcardsData;
}

export const FlashcardsApp: React.FC<FlashcardsAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeData(
        initialData ??
          readKsData<FlashcardsData>(
            FLASHCARDS_SAMPLE,
            (r) => Array.isArray(r.cards) && r.cards.length > 0,
          ),
      ),
    [initialData],
  );

  const [order, setOrder] = useState<number[]>(() => data.cards.map((_, i) => i));
  const [cursor, setCursor] = useState(0);
  const [flipped, setFlipped] = useState(false);
  const [showHint, setShowHint] = useState(false);
  const [ratings, setRatings] = useState<Record<string, Rating>>({});
  const [filterRating, setFilterRating] = useState<Rating | "all">("all");

  useEffect(() => {
    setOrder(data.cards.map((_, i) => i));
    setCursor(0);
    setFlipped(false);
    setShowHint(false);
    setRatings({});
  }, [data]);

  const cardKey = useCallback(
    (card: FlashcardItem, idx: number) => card.id || `card-${idx}`,
    [],
  );

  const visibleOrder = useMemo(() => {
    if (filterRating === "all") return order;
    const filtered = order.filter((idx) => {
      const card = data.cards[idx];
      return card && ratings[cardKey(card, idx)] === filterRating;
    });
    return filtered.length > 0 ? filtered : order;
  }, [order, filterRating, data.cards, ratings, cardKey]);

  const safeCursor = Math.min(cursor, Math.max(0, visibleOrder.length - 1));
  const activeIdx = visibleOrder[safeCursor] ?? 0;
  const activeCard = data.cards[activeIdx];
  const activeKey = activeCard ? cardKey(activeCard, activeIdx) : "";
  const activeRating = ratings[activeKey];

  const stats = useMemo(() => {
    let mastered = 0;
    let good = 0;
    let again = 0;
    data.cards.forEach((c, idx) => {
      const r = ratings[cardKey(c, idx)];
      if (r === "mastered") mastered++;
      else if (r === "good") good++;
      else if (r === "again") again++;
    });
    const unrated = data.cards.length - mastered - good - again;
    return { mastered, good, again, unrated, total: data.cards.length };
  }, [data.cards, ratings, cardKey]);

  const goPrev = useCallback(() => {
    setCursor((c) => (c > 0 ? c - 1 : visibleOrder.length - 1));
    setFlipped(false);
    setShowHint(false);
  }, [visibleOrder.length]);

  const goNext = useCallback(() => {
    setCursor((c) => (c + 1 < visibleOrder.length ? c + 1 : 0));
    setFlipped(false);
    setShowHint(false);
  }, [visibleOrder.length]);

  const handleRate = useCallback(
    (rating: Rating) => {
      if (!activeCard) return;
      setRatings((prev) => ({ ...prev, [activeKey]: rating }));
      setFlipped(false);
      setShowHint(false);
      setCursor((c) => (c + 1 < visibleOrder.length ? c + 1 : 0));
    },
    [activeCard, activeKey, visibleOrder.length],
  );

  const handleShuffle = () => {
    setOrder(shuffleIndices(data.cards.length));
    setCursor(0);
    setFlipped(false);
    setShowHint(false);
  };

  const handleReset = () => {
    setOrder(data.cards.map((_, i) => i));
    setCursor(0);
    setFlipped(false);
    setShowHint(false);
    setRatings({});
    setFilterRating("all");
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      const isButtonTarget =
        tag === "BUTTON" || Boolean(target?.closest?.('button, [role="button"]'));
      if (e.code === "Space" || e.key === " ") {
        if (isButtonTarget) return;
        e.preventDefault();
        setFlipped((f) => !f);
      } else if (e.key === "Enter" && !isButtonTarget) {
        e.preventDefault();
        setFlipped((f) => !f);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        goPrev();
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        goNext();
      } else if (e.key === "1") {
        handleRate("again");
      } else if (e.key === "2") {
        handleRate("good");
      } else if (e.key === "3") {
        handleRate("mastered");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [goPrev, goNext, handleRate]);

  const pctMastered = stats.total > 0 ? Math.round((stats.mastered / stats.total) * 100) : 0;

  return (
    <TemplateShell
      title={data.title}
      subtitle={data.subtitle}
      badge={`闪卡 · ${stats.total} 张`}
      actions={
        <>
          <button type="button" className="ks-btn" onClick={handleShuffle} data-testid="fc-shuffle">
            🔀 随机乱序
          </button>
          <button type="button" className="ks-btn" onClick={handleReset} data-testid="fc-reset">
            ↺ 重置进度
          </button>
        </>
      }
    >
      <div
        className="ks-card"
        style={{ marginBottom: "16px", display: "flex", flexWrap: "wrap", gap: "10px", alignItems: "center", justifyContent: "space-between" }}
      >
        <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" }}>
          <button
            type="button"
            className={`ks-btn ${filterRating === "all" ? "ks-btn-active" : ""}`}
            onClick={() => {
              setFilterRating("all");
              setCursor(0);
            }}
          >
            全部 ({stats.total})
          </button>
          <button
            type="button"
            className={`ks-btn ${filterRating === "mastered" ? "ks-btn-success" : ""}`}
            onClick={() => {
              setFilterRating("mastered");
              setCursor(0);
            }}
            data-testid="fc-stat-mastered"
          >
            已掌握: {stats.mastered}
          </button>
          <button
            type="button"
            className={`ks-btn ${filterRating === "good" ? "ks-btn-warning" : ""}`}
            onClick={() => {
              setFilterRating("good");
              setCursor(0);
            }}
          >
            一般: {stats.good}
          </button>
          <button
            type="button"
            className={`ks-btn ${filterRating === "again" ? "ks-btn-danger" : ""}`}
            onClick={() => {
              setFilterRating("again");
              setCursor(0);
            }}
            data-testid="fc-stat-again"
          >
            需复习: {stats.again}
          </button>
          <span className="ks-subtle">未评: {stats.unrated}</span>
        </div>
        <div style={{ minWidth: "170px", flex: "0 1 220px" }}>
          <div style={{ display: "flex", justifyContent: "space-between", fontSize: "0.78rem", marginBottom: "4px" }}>
            <span className="ks-muted">掌握进度</span>
            <strong>{pctMastered}%</strong>
          </div>
          <div style={{ height: "7px", borderRadius: "999px", background: "var(--ks-surface-muted)", overflow: "hidden" }}>
            <div style={{ width: `${pctMastered}%`, height: "100%", background: "var(--ks-success)", transition: "width 0.25s" }} />
          </div>
        </div>
      </div>

      {activeCard ? (
        <div className="ks-card" style={{ padding: "24px", minHeight: "260px", display: "flex", flexDirection: "column", justifyContent: "space-between" }}>
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px", marginBottom: "14px", flexWrap: "wrap" }}>
            <div style={{ display: "flex", gap: "8px", alignItems: "center", flexWrap: "wrap" }}>
              <span className="ks-badge ks-badge-accent" data-testid="fc-progress">
                {safeCursor + 1} / {visibleOrder.length}
              </span>
              {activeCard.category ? <span className="ks-badge">{activeCard.category}</span> : null}
              {activeRating ? (
                <span
                  className={`ks-badge ${
                    activeRating === "mastered"
                      ? "ks-badge-success"
                      : activeRating === "good"
                        ? "ks-badge-warning"
                        : "ks-badge-danger"
                  }`}
                >
                  {activeRating === "mastered" ? "已掌握" : activeRating === "good" ? "一般" : "需复习"}
                </span>
              ) : null}
            </div>
            <span className="ks-badge">{flipped ? "背面 · 答案" : "正面 · 问题"}</span>
          </div>

          <div
            role="button"
            tabIndex={0}
            aria-label={flipped ? "闪卡背面，点击翻回正面" : "闪卡正面，点击查看答案"}
            data-testid="fc-card-face"
            onClick={() => setFlipped((f) => !f)}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " " || e.code === "Space") {
                e.preventDefault();
                e.stopPropagation();
                setFlipped((f) => !f);
              }
            }}
            style={{
              cursor: "pointer",
              padding: "24px 18px",
              borderRadius: "10px",
              background: "var(--ks-surface-muted)",
              border: "1px dashed var(--ks-border-strong)",
              minHeight: "155px",
              display: "flex",
              flexDirection: "column",
              justifyContent: "center",
              fontSize: "1.08rem",
              whiteSpace: "pre-line",
            }}
          >
            {!flipped ? (
              <div data-testid="fc-front-text">
                <MathText text={activeCard.front} />
              </div>
            ) : (
              <div data-testid="fc-back-text">
                <MathText text={activeCard.back} />
              </div>
            )}
          </div>

          {!flipped && activeCard.hint ? (
            <div style={{ marginTop: "12px" }}>
              <button
                type="button"
                className="ks-btn"
                onClick={() => setShowHint((h) => !h)}
                data-testid="fc-hint-toggle"
              >
                {showHint ? "隐藏提示" : "💡 查看提示"}
              </button>
              {showHint ? (
                <div
                  data-testid="fc-hint-body"
                  style={{
                    marginTop: "8px",
                    padding: "10px 12px",
                    borderRadius: "8px",
                    background: "var(--ks-warning-soft)",
                    fontSize: "0.92rem",
                  }}
                >
                  <MathText text={activeCard.hint} />
                </div>
              ) : null}
            </div>
          ) : null}

          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              justifyContent: "space-between",
              alignItems: "center",
              gap: "10px",
              marginTop: "18px",
              paddingTop: "14px",
              borderTop: "1px solid var(--ks-border)",
            }}
          >
            <div style={{ display: "flex", gap: "8px" }}>
              <button type="button" className="ks-btn" onClick={goPrev} data-testid="fc-prev">
                ← 上一张
              </button>
              <button type="button" className="ks-btn ks-btn-primary" onClick={() => setFlipped((f) => !f)} data-testid="fc-flip">
                {flipped ? "翻回正面 (Space)" : "翻面看答案 (Space)"}
              </button>
              <button type="button" className="ks-btn" onClick={goNext} data-testid="fc-next">
                下一张 →
              </button>
            </div>

            <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
              <button
                type="button"
                className="ks-btn ks-btn-danger"
                onClick={() => handleRate("again")}
                data-testid="fc-rate-again"
              >
                1 · 需复习
              </button>
              <button
                type="button"
                className="ks-btn ks-btn-warning"
                onClick={() => handleRate("good")}
                data-testid="fc-rate-good"
              >
                2 · 一般
              </button>
              <button
                type="button"
                className="ks-btn ks-btn-success"
                onClick={() => handleRate("mastered")}
                data-testid="fc-rate-mastered"
              >
                3 · 已掌握
              </button>
            </div>
          </div>

          {activeCard.tags && activeCard.tags.length > 0 ? (
            <div style={{ marginTop: "12px", display: "flex", gap: "6px", flexWrap: "wrap" }}>
              {activeCard.tags.map((tag) => (
                <span key={tag} className="ks-badge">
                  #{tag}
                </span>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}

      <p className="ks-subtle" style={{ marginTop: "12px", textAlign: "center" }}>
        快捷键：Space / Enter 翻面 · ← / → 切换卡片 · 1 / 2 / 3 自评并跳转下一张
      </p>
    </TemplateShell>
  );
};
