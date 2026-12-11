import React, { useCallback, useEffect, useMemo, useState } from "react";
import { getTemplateUi, resolveTemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { FLASHCARDS_SAMPLE, type FlashcardItem, type FlashcardsData } from "./sampleData";

type Rating = "again" | "good" | "mastered";

function normalizeData(raw: FlashcardsData): FlashcardsData {
  if (!raw || !Array.isArray(raw.cards) || raw.cards.length === 0) {
    return FLASHCARDS_SAMPLE;
  }
  const cards: FlashcardItem[] = raw.cards.map((c) => ({
    id: typeof c.id === "string" && c.id.trim() ? c.id : undefined,
    front: typeof c.front === "string" ? c.front : "",
    back: typeof c.back === "string" ? c.back : "",
    hint: typeof c.hint === "string" && c.hint.trim() ? c.hint : undefined,
    category: typeof c.category === "string" && c.category.trim() ? c.category : undefined,
    tags: Array.isArray(c.tags)
      ? c.tags.filter((t): t is string => typeof t === "string" && t.trim().length > 0)
      : [],
  }));
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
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

  const lang = useMemo(
    () =>
      resolveTemplateLang(data, [
        data.title,
        data.subtitle,
        ...data.cards.slice(0, 6).flatMap((c) => [c.front, c.back, c.category]),
      ]),
    [data],
  );
  const ui = getTemplateUi(lang).flashcards;
  const displayTitle = data.title || ui.defaultTitle;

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
    setFilterRating("all");
  }, [data]);

  const cardKey = useCallback(
    (card: FlashcardItem, idx: number) => card.id || `card-${idx}`,
    [],
  );

  const visibleOrder = useMemo(() => {
    if (filterRating === "all") return order;
    return order.filter((idx) => {
      const card = data.cards[idx];
      return Boolean(card && ratings[cardKey(card, idx)] === filterRating);
    });
  }, [order, filterRating, data.cards, ratings, cardKey]);

  const safeCursor = visibleOrder.length > 0 ? Math.min(cursor, visibleOrder.length - 1) : 0;
  const activeIdx = visibleOrder[safeCursor];
  const activeCard = activeIdx !== undefined ? data.cards[activeIdx] : undefined;
  const activeKey = activeCard && activeIdx !== undefined ? cardKey(activeCard, activeIdx) : "";
  const activeRating = activeKey ? ratings[activeKey] : undefined;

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
    if (visibleOrder.length === 0) return;
    setCursor(safeCursor > 0 ? safeCursor - 1 : visibleOrder.length - 1);
    setFlipped(false);
    setShowHint(false);
  }, [safeCursor, visibleOrder.length]);

  const goNext = useCallback(() => {
    if (visibleOrder.length === 0) return;
    setCursor(safeCursor + 1 < visibleOrder.length ? safeCursor + 1 : 0);
    setFlipped(false);
    setShowHint(false);
  }, [safeCursor, visibleOrder.length]);

  const handleRate = useCallback(
    (rating: Rating) => {
      if (!activeCard || !activeKey) return;
      const remainsVisible = filterRating === "all" || filterRating === rating;
      setRatings((prev) => ({ ...prev, [activeKey]: rating }));
      setFlipped(false);
      setShowHint(false);
      if (remainsVisible) {
        const nextLen = visibleOrder.length;
        setCursor(safeCursor + 1 < nextLen ? safeCursor + 1 : 0);
      } else {
        const nextLen = visibleOrder.length - 1;
        setCursor(nextLen > 0 && safeCursor < nextLen ? safeCursor : 0);
      }
    },
    [activeCard, activeKey, filterRating, safeCursor, visibleOrder.length],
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
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(stats.total)}
      lang={lang}
      actions={
        <>
          <button type="button" className="ks-btn" onClick={handleShuffle} data-testid="fc-shuffle">
            {ui.shuffle}
          </button>
          <button type="button" className="ks-btn" onClick={handleReset} data-testid="fc-reset">
            {ui.reset}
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
            data-testid="fc-stat-all"
          >
            {ui.all(stats.total)}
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
            {ui.masteredStat(stats.mastered)}
          </button>
          <button
            type="button"
            className={`ks-btn ${filterRating === "good" ? "ks-btn-warning" : ""}`}
            onClick={() => {
              setFilterRating("good");
              setCursor(0);
            }}
            data-testid="fc-stat-good"
          >
            {ui.goodStat(stats.good)}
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
            {ui.againStat(stats.again)}
          </button>
          <span className="ks-subtle">{ui.unratedStat(stats.unrated)}</span>
        </div>
        <div style={{ minWidth: "170px", flex: "0 1 220px" }}>
          <div style={{ display: "flex", justifyContent: "space-between", fontSize: "0.78rem", marginBottom: "4px" }}>
            <span className="ks-muted">{ui.masteryProgress}</span>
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
                  {activeRating === "mastered" ? ui.masteredLabel : activeRating === "good" ? ui.goodLabel : ui.againLabel}
                </span>
              ) : null}
            </div>
            <span className="ks-badge">{flipped ? ui.backBadge : ui.frontBadge}</span>
          </div>

          <div
            role="button"
            tabIndex={0}
            aria-label={flipped ? ui.backAria : ui.frontAria}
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
                {showHint ? ui.hideHint : ui.showHint}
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
                {ui.prev}
              </button>
              <button type="button" className="ks-btn ks-btn-primary" onClick={() => setFlipped((f) => !f)} data-testid="fc-flip">
                {flipped ? ui.flipToFront : ui.flipToBack}
              </button>
              <button type="button" className="ks-btn" onClick={goNext} data-testid="fc-next">
                {ui.next}
              </button>
            </div>

            <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
              <button
                type="button"
                className="ks-btn ks-btn-danger"
                onClick={() => handleRate("again")}
                data-testid="fc-rate-again"
              >
                {ui.rateAgain}
              </button>
              <button
                type="button"
                className="ks-btn ks-btn-warning"
                onClick={() => handleRate("good")}
                data-testid="fc-rate-good"
              >
                {ui.rateGood}
              </button>
              <button
                type="button"
                className="ks-btn ks-btn-success"
                onClick={() => handleRate("mastered")}
                data-testid="fc-rate-mastered"
              >
                {ui.rateMastered}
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
      ) : (
        <div
          className="ks-card"
          data-testid="fc-empty-filter"
          style={{ padding: "32px 24px", textAlign: "center", display: "flex", flexDirection: "column", alignItems: "center", gap: "12px" }}
        >
          <p className="ks-muted" style={{ margin: 0 }}>
            {ui.emptyFilter}
          </p>
          <button
            type="button"
            className="ks-btn ks-btn-primary"
            onClick={() => {
              setFilterRating("all");
              setCursor(0);
            }}
            data-testid="fc-clear-filter"
          >
            {ui.showAllCards}
          </button>
        </div>
      )}

      <p className="ks-subtle" style={{ marginTop: "12px", textAlign: "center" }}>
        {ui.shortcuts}
      </p>
    </TemplateShell>
  );
};
