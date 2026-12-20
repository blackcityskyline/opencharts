import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "@/services/api";
import { useUpdateJournalEntry } from "@/services/queries";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("journal mutation account scoping", () => {
  it("forwards the account id to the API when updating an entry", async () => {
    const update = vi.spyOn(api, "updateJournalEntry").mockResolvedValue({ id: "j1" } as never);
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(() => useUpdateJournalEntry(), { wrapper });

    await result.current.mutateAsync({ id: "j1", accountId: "acc-1", notes: "edited" });

    expect(update).toHaveBeenCalledWith("j1", { notes: "edited" }, "acc-1");
  });
});
