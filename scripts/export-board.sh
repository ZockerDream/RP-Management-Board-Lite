#!/bin/sh
# Holt alle Daten der in Lite vorhandenen Funktionen aus dem großen RP-Management-Board. Liest nur.
# Aufruf auf dem Server des großen Boards:
#   sh export-board.sh <ordner> [db-container] [api-container]
# Ergebnis: <ordner>/daten.tsv und <ordner>/dateien.tar (Belege, Fahrzeugbilder, Personenfotos, Hintergründe).
# Darin stehen Passwort-Hashes, verschlüsselte Geheimnisse und medizinische Angaben: nicht weitergeben, nach dem Import löschen.
# Mit dem Container "-" als api-container werden keine Dateien geholt.
set -eu
dir=${1:?Aufruf: sh export-board.sh <ordner> [db-container] [api-container]}
db=${2:-budget-manager-db-1}
api=${3:-budget-manager-api-1}
umask 077
mkdir -p "$dir"

run_sql() { docker exec -i "$db" sh -c 'psql -X -q -A -t -v ON_ERROR_STOP=1 -U "$POSTGRES_USER" -d "$POSTGRES_DB" -F "$(printf "\t")"'; }

run_sql > "$dir/daten.tsv.tmp" <<'SQL'
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY;
-- Abbruch, wenn das Board nicht auf dem Stand ist, für den das Lite-Schema erzeugt wurde
SELECT 1 / (CASE WHEN max(name) = '043_user_people.sql' THEN 1 ELSE 0 END) AS versionspruefung FROM schema_migrations \gset
SELECT '#format', '{"format":"rp-board-export","version":2}';

-- Reihenfolge: Verweise zeigen immer auf weiter oben Stehendes
SELECT 'users', to_jsonb(t) FROM users t;
SELECT 'permissions', to_jsonb(t) FROM permissions t
 WHERE split_part(t.key, ':', 1) NOT IN ('goal','report','training','doc','speedcam','notice','shift','absence','dispatch','recruit','personnel','equipment','invoice','cash','music','apikey');
SELECT 'roles', to_jsonb(t) FROM roles t;
SELECT 'role_permissions', to_jsonb(t) FROM role_permissions t JOIN permissions p ON p.id = t.permission_id
 WHERE split_part(p.key, ':', 1) NOT IN ('goal','report','training','doc','speedcam','notice','shift','absence','dispatch','recruit','personnel','equipment','invoice','cash','music','apikey');
SELECT 'user_roles', to_jsonb(t) FROM user_roles t;
SELECT 'groups', to_jsonb(t) FROM groups t;
SELECT 'group_members', to_jsonb(t) FROM group_members t;
SELECT 'group_roles', to_jsonb(t) FROM group_roles t;
SELECT 'recovery_codes', to_jsonb(t) FROM recovery_codes t;
SELECT 'teams', to_jsonb(t) FROM teams t;
SELECT 'team_ranks', to_jsonb(t) FROM team_ranks t;
SELECT 'team_members', to_jsonb(t) FROM team_members t;
SELECT 'team_groups', to_jsonb(t) FROM team_groups t;
SELECT 'team_group_members', to_jsonb(t) FROM team_group_members t;
-- Rechte auf Aktenarten, Doku-Kategorien und abgewählte Funktionen bleiben weg
SELECT 'team_permissions', to_jsonb(t) FROM team_permissions t
 WHERE t.scope_id IS NULL AND t.module NOT IN ('training','doc','notices','shifts','absences','dispatch','recruiting','personnel','equipment','invoices','cash');
SELECT 'budgets', to_jsonb(t) FROM budgets t;
SELECT 'categories', to_jsonb(t) FROM categories t;
SELECT 'recurring_rules', to_jsonb(t) FROM recurring_rules t;
SELECT 'transactions', to_jsonb(t) FROM transactions t;
SELECT 'attachments', to_jsonb(t) FROM attachments t;
SELECT 'interest_payments', to_jsonb(t) FROM interest_payments t;
SELECT 'work_projects', to_jsonb(t) FROM work_projects t;
SELECT 'work_entries', to_jsonb(t) FROM work_entries t;
SELECT 'work_timers', to_jsonb(t) FROM work_timers t;
SELECT 'people', to_jsonb(t) FROM people t;
SELECT 'person_files', to_jsonb(t) FROM person_files t;
SELECT 'person_file_entries', to_jsonb(t) FROM person_file_entries t;
SELECT 'license_types', to_jsonb(t) FROM license_types t;
SELECT 'licenses', to_jsonb(t) FROM licenses t;
SELECT 'properties', to_jsonb(t) FROM properties t;
SELECT 'vehicles', to_jsonb(t) FROM vehicles t;
SELECT 'vehicle_images', to_jsonb(t) FROM vehicle_images t;
SELECT 'keys', to_jsonb(t) FROM keys t;
SELECT 'key_assignments', to_jsonb(t) FROM key_assignments t;
SELECT 'fleet_groups', to_jsonb(t) FROM fleet_groups t;
SELECT 'fleet_vehicles', to_jsonb(t) FROM fleet_vehicles t;
SELECT 'fleet_checks', to_jsonb(t) FROM fleet_checks t;
SELECT 'fleet_check_items', to_jsonb(t) FROM fleet_check_items t;
SELECT 'calendar_events', to_jsonb(t) FROM calendar_events t;
SELECT 'note_tags', to_jsonb(t) FROM note_tags t;
SELECT 'notes', to_jsonb(t) FROM notes t;
SELECT 'note_tag_links', to_jsonb(t) FROM note_tag_links t;
SELECT 'todos', to_jsonb(t) FROM todos t;
SELECT 'sport_routes', to_jsonb(t) FROM sport_routes t WHERE t.sport_type = 'run';
SELECT 'sport_scores', to_jsonb(t) FROM sport_scores t JOIN sport_routes r ON r.id = t.route_id WHERE r.sport_type = 'run';
SELECT 'notification_prefs', to_jsonb(t) FROM notification_prefs t;
SELECT 'notifications', to_jsonb(t) FROM notifications t;
SELECT 'settings', to_jsonb(t) FROM settings t
 WHERE t.key LIKE 'security.%' OR t.key LIKE 'general.%' OR t.key LIKE 'retention.%' OR t.key = 'mail.enabled';
SELECT 'audit_log', to_jsonb(t) FROM audit_log t;
SELECT 'bug_reports', to_jsonb(t) FROM bug_reports t;
SELECT 'bug_report_comments', to_jsonb(t) FROM bug_report_comments t;

-- Was nicht mitkommt, aber Daten enthält
SELECT '#omitted', coalesce(json_object_agg(name, n), '{}') FROM (
  SELECT table_name AS name,
         (xpath('/row/c/text()', query_to_xml(format('SELECT count(*) AS c FROM public.%I', table_name), false, true, '')))[1]::text::bigint AS n
  FROM information_schema.tables
  WHERE table_schema = 'public' AND table_type = 'BASE TABLE' AND table_name IN (
    'absences','applications','application_notes','api_keys','case_files','case_file_entries','case_file_reports','case_file_evidence',
    'case_file_charges','case_file_attachments','case_file_types','penal_codes','warrants','report_templates','cash_registers','cash_closings',
    'dispatch_units','incidents','dispatch_log','doc_categories','doc_pages','equipment_items','goals','invoices','music_files',
    'notices','polls','payroll_payments','personnel_entries','saved_reports','shifts','speed_cameras','spending_budgets',
    'team_discord','trainings','training_records','transfers','webhooks')
) x WHERE n > 0;
SELECT '#end', '{}';
COMMIT;
SQL
mv "$dir/daten.tsv.tmp" "$dir/daten.tsv"
echo "Daten: $dir/daten.tsv"
grep "^#omitted" "$dir/daten.tsv" | cut -f2 | sed 's/^/Bleibt im großen Board (Zeilen je Tabelle): /'

[ "$api" = - ] && exit 0
run_sql > "$dir/dateien.txt" <<'SQL'
SELECT storage_key FROM attachments
UNION SELECT storage_key FROM vehicle_images
UNION SELECT photo_key FROM people WHERE photo_key IS NOT NULL
UNION SELECT background_key FROM users WHERE background_key IS NOT NULL;
SQL
# Fehlende Dateien melden, statt den Export abzubrechen
docker exec -i "$api" sh -c 'cd "${UPLOAD_DIR:-/data/uploads}" && while IFS= read -r f; do
  [ -z "$f" ] && continue
  if [ -f "$f" ]; then printf "%s\n" "$f"; else echo "Fehlt im Board: $f" >&2; fi
done > /tmp/export-liste && tar -cf - -T /tmp/export-liste && rm /tmp/export-liste' < "$dir/dateien.txt" > "$dir/dateien.tar"
rm "$dir/dateien.txt"
echo "Dateien: $dir/dateien.tar ($(tar -tf "$dir/dateien.tar" | wc -l) Stück)"
