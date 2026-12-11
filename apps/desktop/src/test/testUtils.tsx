import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, type RenderOptions } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter, Route, Routes } from "react-router";

export function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0 },
      mutations: { retry: false },
    },
  });
}

export function renderWithProviders(
  ui: ReactElement,
  {
    route = "/",
    path = "*",
    extraRoutes,
    options,
  }: {
    route?: string;
    path?: string;
    extraRoutes?: ReactElement[];
    options?: Omit<RenderOptions, "wrapper">;
  } = {},
) {
  const qc = createTestQueryClient();
  return render(ui, {
    ...options,
    wrapper: ({ children }) => (
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[route]}>
          <Routes>
            <Route path={path} element={children} />
            {extraRoutes}
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>
    ),
  });
}
