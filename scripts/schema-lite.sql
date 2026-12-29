-- Entfernt aus einem leeren Schema des großen Boards (Stand Migration 043) alles, was nicht in FUNKTIONEN.md abgehakt ist.
-- Aus dem Ergebnis entstand migrations/0001_init.sql (pg_dump --schema-only). Tabellen- und Spaltennamen bleiben gleich.
DROP TABLE absences, api_keys, application_notes, applications, case_file_access, case_file_attachments, case_file_charges,
  case_file_entries, case_file_evidence, case_file_evidence_log, case_file_links, case_file_people, case_file_report_people,
  case_file_reports, case_file_types, case_file_vehicles, case_files, cash_closings, cash_registers, dispatch_log,
  dispatch_units, doc_categories, doc_pages, equipment_issues, equipment_items, goals, incident_units, incidents, invoices,
  music_files, music_recommendations, notice_reads, notices, oauth_states, payroll_payments, penal_codes, personnel_entries,
  poll_votes, polls, provider_connections, report_templates, saved_reports, shift_assignments, shift_templates, shifts,
  speed_cameras, spending_budgets, synced_calendar_events, synced_contacts, team_discord, training_attempts,
  training_questions, training_records, training_sessions, trainings, transfers, warrants, webhooks CASCADE;

DROP FUNCTION IF EXISTS case_file_level;

ALTER TABLE transactions DROP COLUMN goal_id, DROP COLUMN transfer_id;
ALTER TABLE users DROP COLUMN payroll_budget_id, DROP COLUMN payroll_start_date, DROP COLUMN daily_salary,
  DROP COLUMN hourly_rate, DROP COLUMN hourly_bonus_percent, DROP COLUMN spotify_client_id, DROP COLUMN ical_token;

-- Diese Spalte entfernt das große Board nicht per Migration, sondern beim Programmstart (apps/api/src/db.js)
ALTER TABLE properties DROP COLUMN door_pin;

-- Von Hand in 0001_init.sql angepasst: ensure_user_person ohne case_file_people,
-- seed_team_ranks ohne die abgewählten Funktionen, CREATE EXTENSION citext ergänzt.
