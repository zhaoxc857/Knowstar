import { matchRoutes } from "react-router";
import { describe, expect, it } from "vitest";
import { router } from "./router";

describe("Learning workspace routes", () => {
  it("limits the shell to study resources, learning tools and settings", () => {
    const children = router.routes.find((route) => route.path === "/")?.children ?? [];
    const spaces = children.flatMap((route) => route.path?.split("/")[0] ?? []);
    expect(children.filter((route) => route.index)).toHaveLength(1);
    expect(new Set(spaces)).toEqual(new Set([
      "courses", "files", "notes", "review-studio", "plans", "artifacts", "reader",
      "skills", "playground", "profile", "settings", "*",
    ]));
  });

  it("handles unknown saved links without opening a study resource", () => {
    const matches = matchRoutes(router.routes, "/legacy/unknown");
    expect(matches?.at(-1)?.route.path).toBe("*");
  });
});
