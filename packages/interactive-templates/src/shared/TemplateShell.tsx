import React from "react";
import { useKnowStarTheme } from "./theme";
import "./base.css";

export interface TemplateShellProps {
  title: string;
  subtitle?: string;
  badge?: string;
  actions?: React.ReactNode;
  children: React.ReactNode;
}

export const TemplateShell: React.FC<TemplateShellProps> = ({
  title,
  subtitle,
  badge,
  actions,
  children,
}) => {
  const [theme, toggleTheme] = useKnowStarTheme();

  return (
    <div className="ks-shell" data-theme={theme}>
      <header className="ks-header">
        <div>
          <div style={{ display: "flex", alignItems: "center", gap: "8px", flexWrap: "wrap" }}>
            <h1 className="ks-title">{title}</h1>
            {badge ? <span className="ks-badge ks-badge-accent">{badge}</span> : null}
          </div>
          {subtitle ? <p className="ks-subtitle">{subtitle}</p> : null}
        </div>
        <div className="ks-header-actions">
          {actions}
          <button
            type="button"
            className="ks-btn"
            onClick={toggleTheme}
            aria-label={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
            data-testid="ks-theme-toggle"
          >
            {theme === "dark" ? "☀️ 浅色" : "🌙 深色"}
          </button>
        </div>
      </header>
      <main>{children}</main>
    </div>
  );
};
