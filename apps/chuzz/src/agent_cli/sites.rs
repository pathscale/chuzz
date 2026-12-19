//! The site plugins this build of `chuzz-agent` ships. Each lives in its own
//! crate on the `chuzz-site` interface; adding a site is adding its crate here.

use chuzz_site::SiteRegistry;

pub static SITES: SiteRegistry = SiteRegistry(&[&chuzz_site_gemini::GEMINI]);
