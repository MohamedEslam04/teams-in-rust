import type { Issues } from "./issues";

/** The Worker's bindings (wrangler.toml) and secrets. */
export interface Env {
  ISSUES: DurableObjectNamespace<Issues>;
  /** Missing when the account has no rate-limit bindings: that check is then skipped. */
  RL_INSTALL?: RateLimit;
  RL_IP?: RateLimit;
  ACCEPT_REPORTS: string;
  MIN_APP_VERSION: string;
  NEW_ISSUES_PER_DAY: string;
  /** The kill switch of POST /v1/crash: anything but "true" answers 403. */
  ACCEPT_CRASHES: string;
  MIN_CRASH_VERSION: string;
  NEW_CRASH_ISSUES_PER_DAY: string;
  REPO: string;
  GITHUB_APP_ID: string;
  GITHUB_INSTALLATION_ID: string;
  GITHUB_APP_PRIVATE_KEY: string;
}
