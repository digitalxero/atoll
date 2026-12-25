# Atoll design archive

**Reef is the selected design for Atoll.** Open [the website](../index.html) in a browser. The website, [admin demo](../index.html#/admin) and [brand kit](../index.html#/brand) all work offline in that one file.

The [brand guide](../design/BRAND.md) covers the logo, mark, colors, typography and illustrations. Open **Brand kit** in the website footer to download the SVGs or copy the palette.

## Try a residency rule

1. Choose **Open console**. The three postcards show which peers can serve Kelp Works, the sample customer with `customer_id = 'x'`.
2. Use **Check client view** in Oregon, then Frankfurt. AWS is excluded, so Oregon returns zero matching orders. Frankfurt and Tokyo each return the same three.
3. Choose **Edit rule** to preview a different exclusion. Save it and compare the cards, the **SQL editor** results for **Customer x**, and the events under **Changes**. Excluded peers also reject writes for that customer.

**Reset demo** or a reload restores the sample cluster. The placement example on the website runs independently.

**Ctrl K** or **⌘ K** opens console search. Try **Telemetry** to preview an autoscale threshold, **Recovery** to create or restore an in-memory snapshot, and **Audit log** to export the session's actions.

## What this covers

This is a brand and interaction prototype. The local fixture contains all sample rows. The placement checks demonstrate the intended user experience, so never enter sensitive data. Actual isolation, replication, conflict resolution and integrity require a database implementation. The engine, PostgreSQL wire support, client SDKs and telemetry integrations are proposed. The 300,000 writes/s figure is a target. The chart values are illustrative.

## Design archive

The [comparison studio](../index.html#/studio/site) preserves the four original [design directions](../design/DIRECTIONS.md). Append `#/studio/site` to the local file URL to return to it. Use **Website**, **Admin** and **Brand** to compare them. The arrows keep your place as you switch designs. The grid icon returns to the gallery.

Hearts and **My picks** let you try combinations and save notes. These remain separate from the selected Reef experience. Browser storage is optional.

## Rebuild or test

Only development requires Node.js 24 or newer, npm and Task. The prototype uses TypeScript, Preact and esbuild. The source lives under [prototype](./). Each build also creates a compact copy for the inline viewer.

| Command | Purpose |
| --- | --- |
| `task design:build` | Install pinned dependencies and rebuild the offline website, admin demo, studio, logos and palettes. |
| `task design:test` | Check formatting, TypeScript and placement/query behavior. |
| `task design:browser:install` | Install Playwright Chromium if missing. |
| `task design:check` | Rebuild and run the model, browser, responsive layout and automated accessibility checks. |
| `task design:browser ENGINE=firefox` or `task design:browser ENGINE=webkit` | Run the offline flow suite with a matching installed Playwright browser. |

The browser tests use local files. No server, database, cloud account or provider keys are needed.
