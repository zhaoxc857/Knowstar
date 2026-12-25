import { cn } from "@/lib/utils";

export interface BrandLogoProps {
  size?: "xs" | "sm" | "md" | "lg";
  showWordmark?: boolean;
  wordmarkOrder?: "zh-first" | "en-first";
  subtitle?: string;
  className?: string;
}

const SIZE_MAP = {
  xs: "size-6",
  sm: "size-7",
  md: "size-9",
  lg: "size-12",
} as const;

const WORDMARK_SIZE_MAP = {
  xs: "text-xs",
  sm: "text-sm",
  md: "text-[15px]",
  lg: "text-lg",
} as const;

export function BrandLogo({
  size = "md",
  showWordmark = false,
  wordmarkOrder = "zh-first",
  subtitle,
  className,
}: BrandLogoProps) {
  return (
    <div data-testid="brand-logo" className={cn("inline-flex min-w-0 items-center gap-2.5", className)}>
      <img
        src="/logo.svg"
        alt={showWordmark ? "" : "智星 · KnowStar"}
        width="48"
        height="48"
        draggable={false}
        className={cn(SIZE_MAP[size], "shrink-0 drop-shadow-[0_2px_3px_rgba(47,36,94,0.16)]")}
      />

      {showWordmark && (
        <div className="min-w-0 leading-snug">
          <div
            data-testid="brand-wordmark"
            className={cn(
              "flex items-baseline gap-1 truncate font-semibold text-foreground",
              WORDMARK_SIZE_MAP[size],
            )}
          >
            {wordmarkOrder === "en-first" ? (
              <>
                <span>KnowStar</span>
                <span aria-hidden="true" className="text-xs font-normal text-muted-foreground/75">
                  ·
                </span>
                <span className="text-[0.86em] font-medium text-muted-foreground">智星</span>
              </>
            ) : (
              <>
                <span>智星</span>
                <span aria-hidden="true" className="text-xs font-normal text-muted-foreground/75">
                  ·
                </span>
                <span className="text-[0.92em] font-semibold tracking-tight text-foreground/90">
                  KnowStar
                </span>
              </>
            )}
          </div>
          {subtitle && (
            <div className="truncate text-[11px] tracking-normal text-muted-foreground">{subtitle}</div>
          )}
        </div>
      )}
    </div>
  );
}
