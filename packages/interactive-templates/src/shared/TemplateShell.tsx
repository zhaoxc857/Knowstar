import React from "react";
import { getTemplateUi, resolveTemplateLang, type TemplateLang } from "./i18n";
import { useKnowStarTheme } from "./theme";
import "./base.css";

export interface TemplateShellProps {
  title: string;
  subtitle?: string;
  badge?: string;
  lang?: TemplateLang;
  actions?: React.ReactNode;
  children: React.ReactNode;
}

export const TemplateShell: React.FC<TemplateShellProps> = ({
  title,
  subtitle,
  badge,
  lang,
  actions,
  children,
}) => {
  const [theme, toggleTheme] = useKnowStarTheme();
  const effectiveLang = lang ?? resolveTemplateLang(undefined, [title, subtitle]);
  const ui = getTemplateUi(effectiveLang).shell;

  return (
    <div className="ks-shell" data-theme={theme} data-lang={effectiveLang}>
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
            aria-label={theme === "dark" ? ui.switchToLight : ui.switchToDark}
            data-testid="ks-theme-toggle"
          >
            {theme === "dark" ? ui.lightBtn : ui.darkBtn}
          </button>
        </div>
      </header>
      <main>{children}</main>
    </div>
  );
};
