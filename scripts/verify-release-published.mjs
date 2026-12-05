#!/usr/bin/env node
import { verifyRemoteGitHubRelease } from "./release.mjs";

const tagArg = process.argv[2] ?? null;
const res = verifyRemoteGitHubRelease(tagArg);
console.log(`RELEASE_PUBLISHED_OK: ${res.tag} -> ${res.url}`);
for (const asset of res.assets) {
  console.log(`  - ${asset}`);
}
