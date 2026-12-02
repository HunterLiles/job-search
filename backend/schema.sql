PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS jobs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL CHECK (length(trim(title)) BETWEEN 1 AND 160),
  company TEXT NOT NULL CHECK (length(trim(company)) BETWEEN 1 AND 120),
  location TEXT NOT NULL DEFAULT '' CHECK (length(location) <= 160),
  url TEXT NOT NULL CHECK (length(url) BETWEEN 8 AND 2048),
  status TEXT NOT NULL DEFAULT 'opportunity' CHECK (
    status IN ('opportunity', 'applied', 'replied', 'interview', 'offer', 'rejected', 'dismissed')
  ),
  notes TEXT NOT NULL DEFAULT '' CHECK (length(notes) <= 2000),
  description TEXT NOT NULL DEFAULT '',
  posted_on TEXT,
  added_on TEXT NOT NULL DEFAULT (date('now', 'localtime')),
  applied_on TEXT CHECK (
    applied_on IS NULL OR (
      length(applied_on) = 10 AND date(applied_on) IS applied_on
    )
  ),
  -- Lower values show better matches first
  rank INTEGER
);

-- Remember rejected pages briefly so the model does not reread them every day
CREATE TABLE IF NOT EXISTS checked_listings (
  url TEXT PRIMARY KEY,
  checked_on TEXT NOT NULL DEFAULT (date('now', 'localtime'))
);

CREATE TABLE IF NOT EXISTS scheduled_searches (
  run_on TEXT PRIMARY KEY NOT NULL
);
