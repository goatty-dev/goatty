/**
 * /plugins.json: which registry state this deploy shows, and the commit it was
 * built from. The scheduled deploy (.github/workflows/website.yml) compares
 * `sequence` with the registry's index.json and rebuilds `commit` when it
 * went up.
 */
import type { APIRoute } from "astro";
import { getRegistry } from "@/lib/registry";

export const GET: APIRoute = async () => {
  const { sequence, plugins } = await getRegistry();
  const body = {
    sequence,
    commit: process.env.SITE_COMMIT || null,
    plugins: plugins.map((p) => ({
      id: p.id,
      name: p.name,
      version: p.version,
      group: p.group,
      url: `/plugins/${p.id}`,
    })),
  };
  return new Response(`${JSON.stringify(body, null, 2)}\n`, {
    headers: { "Content-Type": "application/json; charset=utf-8" },
  });
};
