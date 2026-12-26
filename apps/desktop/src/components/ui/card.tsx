import type { ComponentPropsWithRef, HTMLAttributes } from "react";
import { cn } from "@/lib/utils";

export function Card({
  className,
  variant = "glass",
  ...props
}: ComponentPropsWithRef<"div"> & { variant?: "glass" | "flat" }) {
  return (
    <div
      className={cn(
        "rounded-2xl border text-card-foreground",
        variant === "flat"
          ? "border-foreground/8 bg-card/45 transition-colors hover:border-primary/20 hover:bg-card/75"
          : "ks-glass-chrome",
        className,
      )}
      {...props}
    />
  );
}
export function CardHeader({ className, ...props }: HTMLAttributes<HTMLDivElement>) {
  return <div className={cn("flex flex-col gap-1.5 p-5", className)} {...props} />;
}
export function CardTitle({ className, ...props }: HTMLAttributes<HTMLHeadingElement>) {
  return <h3 className={cn("font-semibold leading-snug break-words", className)} {...props} />;
}
export function CardDescription({ className, ...props }: HTMLAttributes<HTMLParagraphElement>) {
  return <p className={cn("ks-hint", className)} {...props} />;
}
export function CardContent({ className, ...props }: HTMLAttributes<HTMLDivElement>) {
  return <div className={cn("p-5 pt-0", className)} {...props} />;
}

export function Badge({ className, ...props }: HTMLAttributes<HTMLSpanElement>) {
  return (
    <span
      className={cn(
        "inline-flex items-center rounded-full border border-border/70 bg-accent/45 px-2 py-0.5 text-xs font-medium leading-snug whitespace-nowrap backdrop-blur-xs",
        className,
      )}
      {...props}
    />
  );
}
