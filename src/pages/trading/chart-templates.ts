import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  type ChartPreferences,
  TEMPLATE_PREF_KEYS,
} from "../../hooks/useChartPreferences.ts";
import {
  type ChartTemplateContent,
  chartTemplatesApi,
} from "../../services/api/chart-templates.ts";
import { toast } from "../../services/toast.ts";

/**
 * 51.9 — the template helpers live here, not in the menu component, so the
 * `ui_command` bridge can load a layout without importing a component file.
 */

export function contentToPrefsPatch(
  content: ChartTemplateContent,
): Partial<ChartPreferences> {
  const patch: Record<string, string | number | boolean> = {};
  for (const key of TEMPLATE_PREF_KEYS) {
    const value = content.prefs[key];
    if (value !== undefined) patch[key] = value;
  }
  return patch as Partial<ChartPreferences>;
}

export function useChartTemplates() {
  const queryClient = useQueryClient();
  const { data: templates = [] } = useQuery({
    queryKey: ["chart-templates"] as const,
    queryFn: () => chartTemplatesApi.list(),
    staleTime: 60_000,
    retry: 1,
  });
  const invalidate = () =>
    queryClient.invalidateQueries({ queryKey: ["chart-templates"] });
  const save = useMutation({
    mutationFn: (vars: { name: string; content: ChartTemplateContent }) =>
      chartTemplatesApi.save(vars.name, vars.content),
    onSuccess: invalidate,
    onError: () => toast.error("Templates", "Failed to save template"),
  });
  const remove = useMutation({
    mutationFn: (id: string) => chartTemplatesApi.remove(id),
    onSuccess: invalidate,
    onError: () => toast.error("Templates", "Failed to delete template"),
  });
  return { templates, save, remove };
}
