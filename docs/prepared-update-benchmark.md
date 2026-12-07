# Prepared-update restart latency benchmark plan

Do not run this on a shared machine. Use a disposable Windows VM and isolated
profile, a private NTFS fixture root, fixture-only processes and no real user
shortcuts, registry entries or installed applications. Obtain authorization
before launching any updater or fixture process. Verify that every process
eligible for updater termination belongs to the fixture; abort otherwise.

1. Build the actual Windows packer, updater and fixture application from the
   same revision. Pack a representative, redistributable IDE-sized payload
   with realistic file count, sizes, compression ratios and changed/unchanged
   proportions. Record package and expanded sizes, file count, hardware,
   filesystem, antivirus settings and tool versions. Use identical old and
   new full packages for both arms.
2. Clone an identical portable fixture installation for each trial, with a
   known active app process, full package and private package directory. The
   fixture must isolate or replace shell and registry integration without
   changing the measured apply implementation. Verify the app's output and
   exact post-update payload against the authenticated package after every run.
3. Compare **actual legacy apply** with **actual prepared activation**, including
   the real wait, lifecycle hooks, termination, active-selection writes,
   post-activation integration and launch. For the prepared arm, time background
   download and full-version materialization separately from restart. Include
   any one-time legacy snapshot or launcher installation in the restart arm
   where applicable. Confirm the digest-bound target version was already
   materialized before restart and selected without a payload copy; a fallback
   is not a prepared measurement.
4. Start a monotonic timer at the user's restart request and stop it at an
   application-owned ready signal after the new version is running. Record
   intermediate timestamps for wait/exit, package and stage validation,
   extraction/materialization, each activation rename or selection write,
   hooks, post-activation work, backup verification and quarantine or cleanup,
   process launch, and readiness. Attribute preparation work and restart work
   to separate phases. Report deferred cleanup and retained disk usage; do not
   omit work merely because it occurs after the ready signal.
5. Alternate arms, run warm- and cold-cache trials with at least 30 successful
   samples per arm, and report median, p95, spread, failures and fallback count
   with raw per-trial timestamps. Record CPU, disk reads/writes and peak space.
   Repeat with a larger many-small-file payload and a slower disk profile.

Versioned activation retains previous versions and may leave complete but
unselected directories after interruption. Report that disk use and any cleanup
work separately. Legacy fallback may retain quarantined backups; include its
verification and quarantine cost. Never equate a fast promotion or selection
write with end-to-end restart latency, and make no speedup claim before this
benchmark is complete.
