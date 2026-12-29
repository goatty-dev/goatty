import { defineCollection } from "astro:content";
import { docsLoader } from "@astrojs/starlight/loaders";
import { docsSchema } from "@astrojs/starlight/schema";
import { glob } from "astro/loaders";
import { z } from "astro/zod";

export const collections = {
  docs: defineCollection({
    loader: docsLoader(),
    schema: docsSchema(),
  }),
  // One file per stable release, named by its version (docs/releasing.md).
  changelog: defineCollection({
    loader: glob({
      pattern: "*.md",
      base: "./src/content/changelog",
      // The default drops the dots: 0.4.7 and 0.47 would be the same entry.
      generateId: ({ entry }) => entry.replace(/\.md$/, ""),
    }),
    schema: z.object({ date: z.coerce.date() }),
  }),
};
