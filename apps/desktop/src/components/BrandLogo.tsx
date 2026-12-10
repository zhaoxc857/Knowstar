import { useId } from "react";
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
  md: "text-base",
  lg: "text-lg",
} as const;

export function BrandLogo({
  size = "md",
  showWordmark = false,
  wordmarkOrder = "zh-first",
  subtitle,
  className,
}: BrandLogoProps) {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const bgId = `ks-bg-${uid}`;
  const nebulaTopId = `ks-neb-top-${uid}`;
  const nebulaBottomId = `ks-neb-bot-${uid}`;
  const rimOuterId = `ks-rim-${uid}`;
  const crystalLensId = `ks-lens-${uid}`;
  const lensStrokeId = `ks-lens-str-${uid}`;
  const orbitPrimaryId = `ks-orb-a-${uid}`;
  const orbitSecondaryId = `ks-orb-b-${uid}`;
  const coreAuraId = `ks-aura-${uid}`;
  const starLitId = `ks-star-lit-${uid}`;
  const starShadeId = `ks-star-shd-${uid}`;
  const diagRayId = `ks-diag-${uid}`;
  const coreJewelId = `ks-core-${uid}`;

  return (
    <div data-testid="brand-logo" className={cn("inline-flex items-center gap-2.5", className)}>
      <svg
        xmlns="http://www.w3.org/2000/svg"
        viewBox="0 0 512 512"
        fill="none"
        aria-hidden="true"
        className={cn(SIZE_MAP[size], "shrink-0 rounded-[22.5%] shadow-sm")}
      >
        <defs>
          <linearGradient id={bgId} x1="28" y1="20" x2="484" y2="492" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#1E1B4B" />
            <stop offset="38%" stopColor="#2E2A85" />
            <stop offset="72%" stopColor="#1D4ED8" />
            <stop offset="100%" stopColor="#06B6D4" />
          </linearGradient>
          <radialGradient id={nebulaTopId} cx="392" cy="104" r="276" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#67E8F9" stopOpacity="0.52" />
            <stop offset="48%" stopColor="#38BDF8" stopOpacity="0.22" />
            <stop offset="100%" stopColor="#0EA5E9" stopOpacity="0" />
          </radialGradient>
          <radialGradient id={nebulaBottomId} cx="116" cy="412" r="284" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#A78BFA" stopOpacity="0.44" />
            <stop offset="52%" stopColor="#6366F1" stopOpacity="0.18" />
            <stop offset="100%" stopColor="#1E1B4B" stopOpacity="0" />
          </radialGradient>
          <linearGradient id={rimOuterId} x1="16" y1="12" x2="496" y2="500" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.72" />
            <stop offset="35%" stopColor="#BAE6FD" stopOpacity="0.28" />
            <stop offset="70%" stopColor="#818CF8" stopOpacity="0.24" />
            <stop offset="100%" stopColor="#67E8F9" stopOpacity="0.55" />
          </linearGradient>
          <linearGradient id={crystalLensId} x1="96" y1="84" x2="416" y2="428" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.18" />
            <stop offset="45%" stopColor="#E0F2FE" stopOpacity="0.06" />
            <stop offset="100%" stopColor="#38BDF8" stopOpacity="0.14" />
          </linearGradient>
          <linearGradient id={lensStrokeId} x1="108" y1="92" x2="404" y2="420" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.55" />
            <stop offset="50%" stopColor="#BAE6FD" stopOpacity="0.18" />
            <stop offset="100%" stopColor="#A5F3FC" stopOpacity="0.42" />
          </linearGradient>
          <linearGradient id={orbitPrimaryId} x1="82" y1="170" x2="430" y2="342" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#67E8F9" stopOpacity="0.65" />
            <stop offset="50%" stopColor="#FFFFFF" stopOpacity="0.28" />
            <stop offset="100%" stopColor="#FDE68A" stopOpacity="0.68" />
          </linearGradient>
          <linearGradient id={orbitSecondaryId} x1="94" y1="336" x2="418" y2="176" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#C4B5FD" stopOpacity="0.56" />
            <stop offset="50%" stopColor="#E0F2FE" stopOpacity="0.22" />
            <stop offset="100%" stopColor="#7DD3FC" stopOpacity="0.58" />
          </linearGradient>
          <radialGradient id={coreAuraId} cx="256" cy="256" r="132" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FEF3C7" stopOpacity="0.88" />
            <stop offset="34%" stopColor="#FBBF24" stopOpacity="0.42" />
            <stop offset="68%" stopColor="#38BDF8" stopOpacity="0.18" />
            <stop offset="100%" stopColor="#1E1B4B" stopOpacity="0" />
          </radialGradient>
          <linearGradient id={starLitId} x1="164" y1="88" x2="316" y2="356" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FFFFFF" />
            <stop offset="58%" stopColor="#F0F9FF" />
            <stop offset="100%" stopColor="#BAE6FD" />
          </linearGradient>
          <linearGradient id={starShadeId} x1="224" y1="156" x2="396" y2="412" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#E0F2FE" />
            <stop offset="55%" stopColor="#7DD3FC" />
            <stop offset="100%" stopColor="#38BDF8" />
          </linearGradient>
          <linearGradient id={diagRayId} x1="156" y1="156" x2="356" y2="356" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FEF3C7" stopOpacity="0.92" />
            <stop offset="50%" stopColor="#E0F2FE" stopOpacity="0.78" />
            <stop offset="100%" stopColor="#7DD3FC" stopOpacity="0.88" />
          </linearGradient>
          <radialGradient id={coreJewelId} cx="246" cy="246" r="38" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#FFFBEB" />
            <stop offset="42%" stopColor="#FDE68A" />
            <stop offset="78%" stopColor="#F59E0B" />
            <stop offset="100%" stopColor="#D97706" />
          </radialGradient>
        </defs>

        {/* Base Liquid-Glass Squircle & Nebula */}
        <rect width="512" height="512" rx="116" fill={`url(#${bgId})`} />
        <rect width="512" height="512" rx="116" fill={`url(#${nebulaTopId})`} />
        <rect width="512" height="512" rx="116" fill={`url(#${nebulaBottomId})`} />

        {/* Crown Specular Highlight & Bottom Caustic */}
        <path
          d="M116 10 H396 C454 10 502 58 502 116 V154 C432 196 346 214 256 214 C166 214 80 196 10 154 V116 C10 58 58 10 116 10 Z"
          fill="#FFFFFF"
          fillOpacity="0.09"
        />
        <path
          d="M72 486 C132 462 192 452 256 452 C320 452 380 462 440 486 C426 494 411 498 396 498 H116 C101 498 86 494 72 486 Z"
          fill="#67E8F9"
          fillOpacity="0.11"
        />
        <rect x="6" y="6" width="500" height="500" rx="110" stroke={`url(#${rimOuterId})`} strokeWidth="3.5" />

        {/* Dual Crystal Refraction Lenses */}
        <circle cx="256" cy="256" r="196" fill={`url(#${crystalLensId})`} stroke={`url(#${lensStrokeId})`} strokeWidth="2.4" />
        <circle cx="256" cy="256" r="144" fill="#FFFFFF" fillOpacity="0.035" stroke="#BAE6FD" strokeOpacity="0.22" strokeWidth="1.6" />
        <path
          d="M112 184 A162 162 0 0 1 400 184"
          stroke="#FFFFFF"
          strokeOpacity="0.34"
          strokeWidth="2.5"
          strokeLinecap="round"
        />

        {/* Celestial Astrolabe Cardinal & Intercardinal Degree Ticks */}
        <g stroke="#E0F2FE" strokeLinecap="round">
          <line x1="256" y1="46" x2="256" y2="68" stroke="#FEF3C7" strokeOpacity="0.9" strokeWidth="4" />
          <line x1="466" y1="256" x2="444" y2="256" stroke="#BAE6FD" strokeOpacity="0.82" strokeWidth="4" />
          <line x1="256" y1="466" x2="256" y2="444" stroke="#BAE6FD" strokeOpacity="0.82" strokeWidth="4" />
          <line x1="46" y1="256" x2="68" y2="256" stroke="#BAE6FD" strokeOpacity="0.82" strokeWidth="4" />
          <line x1="256" y1="54" x2="256" y2="68" strokeOpacity="0.52" strokeWidth="2.6" transform="rotate(45 256 256)" />
          <line x1="256" y1="54" x2="256" y2="68" strokeOpacity="0.52" strokeWidth="2.6" transform="rotate(135 256 256)" />
          <line x1="256" y1="54" x2="256" y2="68" strokeOpacity="0.52" strokeWidth="2.6" transform="rotate(225 256 256)" />
          <line x1="256" y1="54" x2="256" y2="68" strokeOpacity="0.52" strokeWidth="2.6" transform="rotate(315 256 256)" />
        </g>
        <path d="M256 36 L262 44 L256 52 L250 44 Z" fill="#FDE68A" fillOpacity="0.95" />

        {/* Intersecting Golden-Ratio Starlight Orbits & Constellation Filaments */}
        <ellipse
          cx="256"
          cy="256"
          rx="178"
          ry="84"
          transform="rotate(-28 256 256)"
          stroke={`url(#${orbitPrimaryId})`}
          strokeWidth="3.5"
        />
        <ellipse
          cx="256"
          cy="256"
          rx="174"
          ry="82"
          transform="rotate(32 256 256)"
          stroke={`url(#${orbitSecondaryId})`}
          strokeWidth="3"
          strokeDasharray="12 9"
        />
        <g stroke="#E0F2FE" strokeOpacity="0.28" strokeWidth="1.8" strokeLinecap="round">
          <line x1="130" y1="158" x2="256" y2="108" />
          <line x1="382" y1="146" x2="256" y2="108" />
          <line x1="382" y1="146" x2="390" y2="348" />
          <line x1="130" y1="158" x2="122" y2="352" />
          <line x1="122" y1="352" x2="256" y2="404" />
          <line x1="390" y1="348" x2="256" y2="404" />
        </g>

        {/* 4 Luminous Constellation Nodes */}
        <circle cx="382" cy="146" r="13" fill="#FBBF24" fillOpacity="0.28" />
        <circle cx="382" cy="146" r="7.5" fill="#FEF3C7" />
        <circle cx="130" cy="158" r="12" fill="#38BDF8" fillOpacity="0.28" />
        <circle cx="130" cy="158" r="7" fill="#BAE6FD" />
        <circle cx="390" cy="348" r="11" fill="#67E8F9" fillOpacity="0.25" />
        <circle cx="390" cy="348" r="6.5" fill="#E0F2FE" />
        <circle cx="122" cy="352" r="11" fill="#A78BFA" fillOpacity="0.26" />
        <circle cx="122" cy="352" r="6.5" fill="#DDD6FE" />

        {/* Faceted 8-Ray Polaris Wisdom Core (智星) */}
        <circle cx="256" cy="256" r="132" fill={`url(#${coreAuraId})`} />
        <path
          d="M256 256 L160 160 L232 214 Z M256 256 L352 160 L298 232 Z M256 256 L352 352 L280 298 Z M256 256 L160 352 L214 280 Z"
          fill={`url(#${diagRayId})`}
        />
        <path
          d="M256 256 L160 160 L214 232 Z M256 256 L352 160 L280 214 Z M256 256 L352 352 L298 280 Z M256 256 L160 352 L232 298 Z"
          fill="#7DD3FC"
          fillOpacity="0.52"
        />
        <path
          d="M256 72 C266 178 290 222 440 256 C290 290 266 334 256 440 C246 334 222 290 72 256 C222 222 246 178 256 72 Z"
          fill={`url(#${starLitId})`}
        />
        <path d="M256 72 C266 178 278 214 292 220 L256 256 Z" fill={`url(#${starShadeId})`} fillOpacity="0.65" />
        <path d="M440 256 C334 266 298 278 292 292 L256 256 Z" fill={`url(#${starShadeId})`} fillOpacity="0.72" />
        <path d="M256 440 C266 334 278 298 292 292 L256 256 Z" fill={`url(#${starShadeId})`} fillOpacity="0.78" />
        <path d="M72 256 C178 266 214 278 220 292 L256 256 Z" fill={`url(#${starShadeId})`} fillOpacity="0.58" />
        <path
          d="M256 82 V430 M82 256 H430"
          stroke="#FFFFFF"
          strokeOpacity="0.68"
          strokeWidth="2.2"
          strokeLinecap="round"
        />
        <circle cx="256" cy="256" r="34" fill="#FFFFFF" fillOpacity="0.28" />
        <circle
          cx="256"
          cy="256"
          r="27"
          fill={`url(#${coreJewelId})`}
          stroke="#FFFBEB"
          strokeOpacity="0.85"
          strokeWidth="2"
        />
        <circle cx="248" cy="248" r="8.5" fill="#FFFFFF" fillOpacity="0.92" />
      </svg>

      {showWordmark && (
        <div className="min-w-0 leading-tight">
          <div
            data-testid="brand-wordmark"
            className={cn(
              "flex items-baseline gap-1.5 truncate font-semibold tracking-tight text-foreground",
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
            <div className="truncate text-[11px] text-muted-foreground">{subtitle}</div>
          )}
        </div>
      )}
    </div>
  );
}
