-- Drop the per-expansion `vanilla.bug_report` table (added in 0061): bug/suggestion reports now live
-- in the shared, cross-expansion `support.bug_report` in the realmd database (realmd migration
-- 0007_support_bug_report.sql), so a vanilla/TBC/WotLK world server all report to one place. The old
-- per-expansion table is no longer written or read.
-- upstream: `WorldSession::HandleBugOpcode`.
DROP TABLE IF EXISTS vanilla.bug_report;
