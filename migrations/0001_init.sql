-- Erzeugt aus dem Schema des großen Boards, siehe scripts/schema-lite.sql
CREATE EXTENSION IF NOT EXISTS citext WITH SCHEMA public;

SET check_function_bodies = false;

CREATE FUNCTION public.ensure_user_person(p_user uuid) RETURNS void
    LANGUAGE plpgsql
    AS $$
DECLARE
  u_name text;
  pid uuid;
BEGIN
  SELECT btrim(name) INTO u_name FROM users WHERE id = p_user AND deleted_at IS NULL AND NOT no_person;
  IF u_name IS NULL OR u_name = '' OR EXISTS (SELECT 1 FROM people WHERE user_id = p_user) THEN
    RETURN;
  END IF;
  SELECT p.id INTO pid FROM people p
   WHERE p.user_id IS NULL AND lower(btrim(p.name)) = lower(u_name)
   ORDER BY (SELECT count(*) FROM person_files f WHERE f.person_id = p.id)
          + (SELECT count(*) FROM person_file_entries e WHERE e.person_id = p.id) DESC,
            p.active DESC, p.id
   LIMIT 1;
  IF pid IS NULL THEN
    INSERT INTO people (name, kind, user_id) VALUES (u_name, 'employee', p_user);
  ELSE
    UPDATE people SET user_id = p_user WHERE id = pid;
  END IF;
END
$$;

CREATE FUNCTION public.seed_team_ranks(p_team uuid) RETURNS void
    LANGUAGE plpgsql
    AS $$
DECLARE
  lead_id uuid;
  member_id uuid;
  reader_id uuid;
BEGIN
  INSERT INTO team_ranks (team_id, name, position) VALUES (p_team, 'Leitung', 30) RETURNING id INTO lead_id;
  INSERT INTO team_ranks (team_id, name, position) VALUES (p_team, 'Mitglied', 20) RETURNING id INTO member_id;
  INSERT INTO team_ranks (team_id, name, position) VALUES (p_team, 'Leser', 10) RETURNING id INTO reader_id;
  INSERT INTO team_permissions (team_id, rank_id, module, level)
  SELECT p_team, r.id, d.module, CASE r.kind WHEN 'lead' THEN d.lead WHEN 'member' THEN d.member ELSE d.reader END
  FROM (VALUES (lead_id, 'lead'), (member_id, 'member'), (reader_id, 'reader')) r(id, kind)
  CROSS JOIN (VALUES
    ('members', 4, 2, 2), ('budget', 4, 3, 2), ('work', 4, 3, 1), ('calendar', 3, 3, 2), ('notes', 3, 3, 2),
    ('todos', 3, 3, 2), ('sport', 3, 3, 2), ('vehicle', 4, 4, 2), ('property', 4, 4, 2),
    ('key', 4, 4, 2), ('casefile', 4, 4, 2), ('license', 4, 4, 2),
    ('fleet', 4, 2, 2)
  ) d(module, lead, member, reader);
END
$$;

CREATE FUNCTION public.team_level(p_team uuid, p_user uuid, p_module text, p_scope uuid DEFAULT NULL::uuid) RETURNS smallint
    LANGUAGE sql STABLE
    AS $$
  WITH member AS (
    SELECT is_owner, rank_id FROM team_members WHERE team_id = p_team AND user_id = p_user
  ), subject_rows AS (
    SELECT p.user_id IS NOT NULL AS personal, COALESCE(p.rank_id, p.group_id, p.user_id) AS subject, p.scope_id, p.level
    FROM team_permissions p
    WHERE p.team_id = p_team AND p.module = p_module AND (p.scope_id IS NULL OR p.scope_id = p_scope)
      AND (p.user_id = p_user
        OR p.rank_id = (SELECT rank_id FROM member)
        OR p.group_id IN (SELECT gm.group_id FROM team_group_members gm WHERE gm.team_id = p_team AND gm.user_id = p_user))
  ), per_subject AS (
    SELECT DISTINCT ON (subject) personal, level FROM subject_rows ORDER BY subject, scope_id IS NULL
  )
  SELECT (CASE
    WHEN NOT EXISTS (SELECT 1 FROM member) THEN 0
    WHEN (SELECT is_owner FROM member) THEN 4
    ELSE COALESCE((SELECT level FROM per_subject WHERE personal), (SELECT max(level) FROM per_subject WHERE NOT personal), 0)
  END)::smallint
$$;

CREATE FUNCTION public.users_person_insert() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  PERFORM ensure_user_person(NEW.id);
  RETURN NULL;
END
$$;

CREATE FUNCTION public.users_person_update() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  IF NEW.deleted_at IS NOT NULL OR NEW.no_person THEN
    UPDATE people SET user_id = NULL WHERE user_id = NEW.id;
    RETURN NULL;
  END IF;
  IF OLD.name IS DISTINCT FROM NEW.name AND btrim(NEW.name) <> '' THEN
    UPDATE people SET name = btrim(NEW.name) WHERE user_id = NEW.id;
  END IF;
  PERFORM ensure_user_person(NEW.id);
  RETURN NULL;
END
$$;

CREATE TABLE public.attachments (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    transaction_id uuid NOT NULL,
    storage_key text NOT NULL,
    original_name text NOT NULL,
    mime text NOT NULL,
    size integer NOT NULL,
    sha256 text NOT NULL
);

CREATE TABLE public.audit_log (
    id bigint NOT NULL,
    user_id uuid,
    user_name text,
    action text NOT NULL,
    entity text,
    entity_id text,
    ip text,
    details jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

ALTER TABLE public.audit_log ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME public.audit_log_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE public.backups (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    filename text NOT NULL,
    size bigint DEFAULT 0 NOT NULL,
    status text DEFAULT 'running'::text NOT NULL,
    error text,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT backups_status_check CHECK ((status = ANY (ARRAY['running'::text, 'ok'::text, 'failed'::text])))
);

CREATE TABLE public.budgets (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    type text NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    currency text DEFAULT 'EUR'::text NOT NULL,
    period_type text DEFAULT 'monthly'::text NOT NULL,
    period_start date,
    period_end date,
    limit_amount numeric(14,2) DEFAULT 0 NOT NULL,
    archived boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    interest_rate numeric(8,4),
    interest_period text,
    interest_since date,
    CONSTRAINT budgets_check CHECK ((((type = 'solo'::text) AND (owner_user_id IS NOT NULL) AND (team_id IS NULL)) OR ((type = 'shared'::text) AND (team_id IS NOT NULL) AND (owner_user_id IS NULL)))),
    CONSTRAINT budgets_interest_complete CHECK ((((interest_rate IS NULL) = (interest_period IS NULL)) AND ((interest_rate IS NULL) = (interest_since IS NULL)))),
    CONSTRAINT budgets_interest_period_check CHECK ((interest_period = ANY (ARRAY['daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text]))),
    CONSTRAINT budgets_interest_rate_check CHECK (((interest_rate > (0)::numeric) AND (interest_rate <= (100)::numeric))),
    CONSTRAINT budgets_limit_amount_check CHECK ((limit_amount >= (0)::numeric)),
    CONSTRAINT budgets_period_type_check CHECK ((period_type = ANY (ARRAY['daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text, 'custom'::text, 'goal'::text]))),
    CONSTRAINT budgets_type_check CHECK ((type = ANY (ARRAY['solo'::text, 'shared'::text])))
);

CREATE TABLE public.bug_report_comments (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    report_id bigint NOT NULL,
    user_id uuid,
    body text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT bug_report_comments_body_check CHECK (((length(body) >= 1) AND (length(body) <= 5000)))
);

CREATE TABLE public.bug_reports (
    id bigint NOT NULL,
    user_id uuid NOT NULL,
    title text NOT NULL,
    description text NOT NULL,
    steps text DEFAULT ''::text NOT NULL,
    github_issue_number integer,
    github_url text,
    github_sync_error text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT bug_reports_description_check CHECK (((length(description) >= 20) AND (length(description) <= 10000))),
    CONSTRAINT bug_reports_steps_check CHECK ((length(steps) <= 5000)),
    CONSTRAINT bug_reports_title_check CHECK (((length(title) >= 5) AND (length(title) <= 120)))
);

CREATE SEQUENCE public.bug_reports_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE public.bug_reports_id_seq OWNED BY public.bug_reports.id;

CREATE TABLE public.calendar_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_id uuid NOT NULL,
    team_id uuid,
    type text NOT NULL,
    title text NOT NULL,
    date date NOT NULL,
    start_time time without time zone,
    end_time time without time zone,
    all_day boolean DEFAULT false NOT NULL,
    repeat text DEFAULT 'none'::text NOT NULL,
    remind text DEFAULT 'none'::text NOT NULL,
    amount numeric(14,2),
    note text DEFAULT ''::text NOT NULL,
    last_reminded date,
    repeat_interval integer DEFAULT 1 NOT NULL,
    CONSTRAINT calendar_events_remind_check CHECK ((remind = ANY (ARRAY['none'::text, '1d'::text, '3d'::text, '7d'::text, '14d'::text]))),
    CONSTRAINT calendar_events_repeat_check CHECK ((repeat = ANY (ARRAY['none'::text, 'daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text, 'custom'::text]))),
    CONSTRAINT calendar_events_repeat_interval_check CHECK (((repeat_interval >= 1) AND (repeat_interval <= 3650))),
    CONSTRAINT calendar_events_type_check CHECK ((type = ANY (ARRAY['team'::text, 'personal'::text])))
);

CREATE TABLE public.categories (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    budget_id uuid NOT NULL,
    name text NOT NULL,
    limit_amount numeric(14,2),
    color text,
    CONSTRAINT categories_limit_amount_check CHECK (((limit_amount IS NULL) OR (limit_amount >= (0)::numeric)))
);

CREATE TABLE public.fleet_check_items (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    check_id uuid NOT NULL,
    vehicle_id uuid,
    group_name text NOT NULL,
    group_sort integer DEFAULT 0 NOT NULL,
    show_model boolean DEFAULT false NOT NULL,
    plate text NOT NULL,
    model text DEFAULT ''::text NOT NULL,
    vehicle_sort integer DEFAULT 0 NOT NULL,
    odometer_km integer,
    last_service_on date,
    first_aid_kit_until date,
    accessories_complete boolean DEFAULT false NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    CONSTRAINT fleet_check_items_note_check CHECK ((length(note) <= 2000)),
    CONSTRAINT fleet_check_items_odometer_km_check CHECK ((odometer_km >= 0))
);

CREATE TABLE public.fleet_checks (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    checked_on date NOT NULL,
    done boolean DEFAULT false NOT NULL,
    done_at timestamp with time zone,
    done_by uuid,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.fleet_groups (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    name text NOT NULL,
    show_model boolean DEFAULT false NOT NULL,
    sort integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT fleet_groups_name_check CHECK (((length(name) >= 1) AND (length(name) <= 100)))
);

CREATE TABLE public.fleet_vehicles (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    group_id uuid NOT NULL,
    plate text NOT NULL,
    model text DEFAULT ''::text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    sort integer DEFAULT 0 NOT NULL,
    active boolean DEFAULT true NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT fleet_vehicles_model_check CHECK ((length(model) <= 100)),
    CONSTRAINT fleet_vehicles_note_check CHECK ((length(note) <= 2000)),
    CONSTRAINT fleet_vehicles_plate_check CHECK (((length(plate) >= 1) AND (length(plate) <= 20)))
);

CREATE TABLE public.group_members (
    group_id uuid NOT NULL,
    user_id uuid NOT NULL,
    is_leader boolean DEFAULT false NOT NULL
);

CREATE TABLE public.group_roles (
    group_id uuid NOT NULL,
    role_id uuid NOT NULL
);

CREATE TABLE public.groups (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    auto_domain text,
    leader_can_manage boolean DEFAULT false NOT NULL
);

CREATE TABLE public.idempotency_keys (
    key text NOT NULL,
    user_id uuid NOT NULL,
    response jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE SEQUENCE public.incident_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

CREATE TABLE public.interest_payments (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    budget_id uuid NOT NULL,
    period_start date NOT NULL,
    period_end date NOT NULL,
    rate numeric(8,4) NOT NULL,
    period text NOT NULL,
    average_balance numeric(16,2) NOT NULL,
    amount numeric(14,2) NOT NULL,
    transaction_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.invitations (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    email public.citext NOT NULL,
    role_id uuid,
    team_id uuid,
    token_hash text NOT NULL,
    invited_by uuid,
    expires_at timestamp with time zone NOT NULL,
    accepted_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    rank_id uuid
);

CREATE SEQUENCE public.invoice_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

CREATE TABLE public.job_runs (
    name text NOT NULL,
    last_run timestamp with time zone,
    last_status text,
    last_duration_ms integer,
    last_error text
);

CREATE TABLE public.key_assignments (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    key_id uuid NOT NULL,
    person_id uuid,
    copy_no integer NOT NULL,
    issued_at timestamp with time zone DEFAULT now() NOT NULL,
    due_at date,
    returned_at timestamp with time zone,
    lost_at timestamp with time zone,
    issued_by_user_id uuid,
    receipt_signed boolean DEFAULT false NOT NULL
);

CREATE TABLE public.keys (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    code text NOT NULL,
    label text NOT NULL,
    kind text DEFAULT 'Haustür'::text NOT NULL,
    property_id uuid,
    vehicle_id uuid,
    copies integer DEFAULT 1 NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    cost_amount numeric(14,2),
    cost_interval text,
    cost_budget_id uuid,
    cost_category_id uuid,
    cost_tracking boolean DEFAULT true NOT NULL,
    cost_recurring_id uuid,
    owner_user_id uuid,
    team_id uuid,
    cost_interval_count integer DEFAULT 1 NOT NULL,
    CONSTRAINT keys_check CHECK (((property_id IS NOT NULL) OR (vehicle_id IS NOT NULL))),
    CONSTRAINT keys_check1 CHECK (((cost_amount IS NULL) OR ((cost_interval IS NOT NULL) AND (cost_budget_id IS NOT NULL)))),
    CONSTRAINT keys_copies_check CHECK (((copies >= 1) AND (copies <= 99))),
    CONSTRAINT keys_cost_interval_check CHECK ((cost_interval = ANY (ARRAY['once'::text, 'daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text, 'custom'::text]))),
    CONSTRAINT keys_cost_interval_count_check CHECK (((cost_interval_count >= 1) AND (cost_interval_count <= 3650))),
    CONSTRAINT keys_owner_scope_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL)))
);

CREATE TABLE public.license_types (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    validity_months integer,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT license_types_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT license_types_description_check CHECK ((length(description) <= 2000)),
    CONSTRAINT license_types_name_check CHECK (((length(name) >= 1) AND (length(name) <= 100))),
    CONSTRAINT license_types_validity_months_check CHECK (((validity_months >= 1) AND (validity_months <= 1200)))
);

CREATE TABLE public.licenses (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    type_id uuid NOT NULL,
    person_id uuid NOT NULL,
    number text DEFAULT ''::text NOT NULL,
    issued_on date DEFAULT CURRENT_DATE NOT NULL,
    valid_until date,
    issuer text DEFAULT ''::text NOT NULL,
    status text DEFAULT 'valid'::text NOT NULL,
    status_reason text DEFAULT ''::text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT licenses_check CHECK (((valid_until IS NULL) OR (valid_until >= issued_on))),
    CONSTRAINT licenses_issuer_check CHECK ((length(issuer) <= 100)),
    CONSTRAINT licenses_note_check CHECK ((length(note) <= 2000)),
    CONSTRAINT licenses_number_check CHECK ((length(number) <= 60)),
    CONSTRAINT licenses_status_check CHECK ((status = ANY (ARRAY['valid'::text, 'suspended'::text, 'revoked'::text]))),
    CONSTRAINT licenses_status_reason_check CHECK ((length(status_reason) <= 500))
);

CREATE TABLE public.note_tag_links (
    note_id uuid NOT NULL,
    tag_id uuid NOT NULL
);

CREATE TABLE public.note_tags (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    color text DEFAULT 'neutral'::text NOT NULL,
    "position" integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT note_tags_color_check CHECK ((color = ANY (ARRAY['neutral'::text, 'primary'::text, 'ok'::text, 'warn'::text, 'bad'::text]))),
    CONSTRAINT note_tags_name_check CHECK ((((length(name) >= 1) AND (length(name) <= 30)) AND (name = btrim(name))))
);

CREATE TABLE public.notes (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    title text DEFAULT ''::text NOT NULL,
    body text DEFAULT ''::text NOT NULL,
    pinned boolean DEFAULT false NOT NULL,
    created_by uuid,
    updated_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    archived_at timestamp with time zone,
    archived_by uuid,
    CONSTRAINT notes_body_check CHECK ((length(body) <= 50000)),
    CONSTRAINT notes_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT notes_check1 CHECK (((title <> ''::text) OR (body <> ''::text))),
    CONSTRAINT notes_title_check CHECK ((length(title) <= 150))
);

CREATE TABLE public.notification_prefs (
    user_id uuid NOT NULL,
    kind text NOT NULL,
    in_app boolean DEFAULT true NOT NULL,
    email boolean DEFAULT false NOT NULL
);

CREATE TABLE public.notifications (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    kind text NOT NULL,
    title text NOT NULL,
    body text DEFAULT ''::text NOT NULL,
    dedupe_key text,
    read_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE SEQUENCE public.offer_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

CREATE TABLE public.password_resets (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    token_hash text NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    used_at timestamp with time zone
);

CREATE TABLE public.people (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    kind text DEFAULT 'employee'::text NOT NULL,
    function text DEFAULT ''::text NOT NULL,
    phone text DEFAULT ''::text NOT NULL,
    email text DEFAULT ''::text NOT NULL,
    user_id uuid,
    active boolean DEFAULT true NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    birth_date date,
    gender text DEFAULT ''::text NOT NULL,
    address text DEFAULT ''::text NOT NULL,
    nationality text DEFAULT ''::text NOT NULL,
    height_cm smallint,
    features text DEFAULT ''::text NOT NULL,
    aliases text DEFAULT ''::text NOT NULL,
    photo_key text,
    photo_mime text,
    CONSTRAINT people_address_check CHECK ((length(address) <= 300)),
    CONSTRAINT people_aliases_check CHECK ((length(aliases) <= 300)),
    CONSTRAINT people_features_check CHECK ((length(features) <= 1000)),
    CONSTRAINT people_gender_check CHECK ((length(gender) <= 30)),
    CONSTRAINT people_height_cm_check CHECK (((height_cm >= 30) AND (height_cm <= 260))),
    CONSTRAINT people_kind_check CHECK ((kind = ANY (ARRAY['employee'::text, 'external'::text, 'family'::text]))),
    CONSTRAINT people_nationality_check CHECK ((length(nationality) <= 60))
);

CREATE TABLE public.permissions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    key text NOT NULL
);

CREATE TABLE public.person_file_entries (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    person_id uuid NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    entry_date date DEFAULT CURRENT_DATE NOT NULL,
    kind text DEFAULT ''::text NOT NULL,
    body text NOT NULL,
    created_by uuid,
    updated_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT person_file_entries_body_check CHECK (((length(body) >= 1) AND (length(body) <= 20000))),
    CONSTRAINT person_file_entries_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT person_file_entries_kind_check CHECK ((length(kind) <= 60))
);

CREATE TABLE public.person_files (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    person_id uuid NOT NULL,
    warnings text[] DEFAULT '{}'::text[] NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    blood_type text DEFAULT ''::text NOT NULL,
    allergies text DEFAULT ''::text NOT NULL,
    conditions text DEFAULT ''::text NOT NULL,
    medications text DEFAULT ''::text NOT NULL,
    emergency_contact text DEFAULT ''::text NOT NULL,
    updated_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT person_files_allergies_check CHECK ((length(allergies) <= 1000)),
    CONSTRAINT person_files_blood_type_check CHECK ((length(blood_type) <= 10)),
    CONSTRAINT person_files_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT person_files_conditions_check CHECK ((length(conditions) <= 2000)),
    CONSTRAINT person_files_emergency_contact_check CHECK ((length(emergency_contact) <= 200)),
    CONSTRAINT person_files_medications_check CHECK ((length(medications) <= 1000)),
    CONSTRAINT person_files_notes_check CHECK ((length(notes) <= 20000))
);

CREATE TABLE public.properties (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    type text DEFAULT 'home'::text NOT NULL,
    address text DEFAULT ''::text NOT NULL,
    responsible_person_id uuid,
    maintenance_due date,
    maintenance_note text DEFAULT ''::text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    cost_amount numeric(14,2),
    cost_interval text,
    cost_budget_id uuid,
    cost_category_id uuid,
    cost_tracking boolean DEFAULT true NOT NULL,
    cost_recurring_id uuid,
    owner_user_id uuid,
    team_id uuid,
    door_pin_enc text,
    cost_interval_count integer DEFAULT 1 NOT NULL,
    CONSTRAINT properties_check CHECK (((cost_amount IS NULL) OR ((cost_interval IS NOT NULL) AND (cost_budget_id IS NOT NULL)))),
    CONSTRAINT properties_cost_interval_check CHECK ((cost_interval = ANY (ARRAY['once'::text, 'daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text, 'custom'::text]))),
    CONSTRAINT properties_cost_interval_count_check CHECK (((cost_interval_count >= 1) AND (cost_interval_count <= 3650))),
    CONSTRAINT properties_owner_scope_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT properties_type_check CHECK ((type = ANY (ARRAY['home'::text, 'office'::text, 'storage'::text, 'holiday'::text])))
);

CREATE TABLE public.recovery_codes (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    code_hash text NOT NULL,
    used_at timestamp with time zone
);

CREATE TABLE public.recurring_rules (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    budget_id uuid NOT NULL,
    category_id uuid,
    created_by uuid,
    type text NOT NULL,
    amount numeric(14,2) NOT NULL,
    frequency text NOT NULL,
    "interval" integer DEFAULT 1 NOT NULL,
    start_date date NOT NULL,
    end_date date,
    next_run date NOT NULL,
    active boolean DEFAULT true NOT NULL,
    source text DEFAULT 'manual'::text NOT NULL,
    asset_type text,
    asset_id uuid,
    income_kind text DEFAULT 'other'::text NOT NULL,
    recipient_user_id uuid,
    recipient_budget_id uuid,
    recipient_status text,
    CONSTRAINT recurring_income_kind_type_check CHECK (((type = 'income'::text) OR (income_kind = 'other'::text))),
    CONSTRAINT recurring_rules_amount_check CHECK ((amount > (0)::numeric)),
    CONSTRAINT recurring_rules_frequency_check CHECK ((frequency = ANY (ARRAY['daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text, 'custom'::text]))),
    CONSTRAINT recurring_rules_income_kind_check CHECK ((income_kind = ANY (ARRAY['other'::text, 'salary'::text]))),
    CONSTRAINT recurring_rules_interval_check CHECK ((("interval" >= 1) AND ("interval" <= 3650))),
    CONSTRAINT recurring_rules_recipient_state_check CHECK ((((recipient_user_id IS NULL) AND (recipient_budget_id IS NULL)) OR ((recipient_user_id IS NOT NULL) AND (recipient_status IS NOT NULL)))),
    CONSTRAINT recurring_rules_recipient_status_check CHECK ((recipient_status = ANY (ARRAY['pending'::text, 'accepted'::text, 'declined'::text, 'revoked'::text]))),
    CONSTRAINT recurring_rules_source_check CHECK ((source = ANY (ARRAY['manual'::text, 'asset'::text]))),
    CONSTRAINT recurring_rules_type_check CHECK ((type = ANY (ARRAY['income'::text, 'expense'::text])))
);

CREATE TABLE public.role_permissions (
    role_id uuid NOT NULL,
    permission_id uuid NOT NULL
);

CREATE TABLE public.roles (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    is_system boolean DEFAULT false NOT NULL,
    is_default boolean DEFAULT false NOT NULL,
    data_scope text DEFAULT 'all'::text NOT NULL,
    max_budgets integer,
    CONSTRAINT roles_data_scope_check CHECK ((data_scope = ANY (ARRAY['all'::text, 'groups'::text, 'own'::text])))
);

CREATE TABLE public.sessions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    refresh_hash text NOT NULL,
    user_agent text,
    ip text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    revoked_at timestamp with time zone
);

CREATE TABLE public.settings (
    key text NOT NULL,
    value jsonb NOT NULL
);

CREATE TABLE public.sport_routes (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    sport_type text DEFAULT 'run'::text NOT NULL,
    name text NOT NULL,
    checkpoints integer DEFAULT 0 NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    laps integer DEFAULT 1 NOT NULL,
    CONSTRAINT sport_routes_checkpoints_check CHECK ((checkpoints >= 0)),
    CONSTRAINT sport_routes_laps_check CHECK (((laps >= 1) AND (laps <= 1000))),
    CONSTRAINT sport_routes_sport_type_check CHECK ((sport_type = ANY (ARRAY['run'::text, 'swim'::text, 'bike'::text])))
);

CREATE TABLE public.sport_scores (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    route_id uuid NOT NULL,
    user_id uuid NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    achieved_on date DEFAULT CURRENT_DATE NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    duration_ms bigint,
    CONSTRAINT sport_scores_duration_ms_check CHECK ((duration_ms >= 0))
);

CREATE TABLE public.team_group_members (
    group_id uuid NOT NULL,
    team_id uuid NOT NULL,
    user_id uuid NOT NULL
);

CREATE TABLE public.team_groups (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    name text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT team_groups_description_check CHECK ((length(description) <= 500)),
    CONSTRAINT team_groups_name_check CHECK (((length(name) >= 1) AND (length(name) <= 60)))
);

CREATE TABLE public.team_members (
    team_id uuid NOT NULL,
    user_id uuid NOT NULL,
    is_owner boolean DEFAULT false NOT NULL,
    rank_id uuid
);

CREATE TABLE public.team_permissions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    rank_id uuid,
    group_id uuid,
    user_id uuid,
    module text NOT NULL,
    scope_id uuid,
    level smallint NOT NULL,
    CONSTRAINT team_permissions_check CHECK ((num_nonnulls(rank_id, group_id, user_id) = 1)),
    CONSTRAINT team_permissions_level_check CHECK (((level >= 0) AND (level <= 4))),
    CONSTRAINT team_permissions_module_check CHECK (((length(module) >= 1) AND (length(module) <= 40)))
);

CREATE TABLE public.team_ranks (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    team_id uuid NOT NULL,
    name text NOT NULL,
    "position" integer NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT team_ranks_name_check CHECK (((length(name) >= 1) AND (length(name) <= 60)))
);

CREATE TABLE public.teams (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    owner_id uuid NOT NULL,
    status text DEFAULT 'active'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT teams_status_check CHECK ((status = ANY (ARRAY['active'::text, 'archived'::text])))
);

CREATE TABLE public.todos (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    title text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    due_date date,
    done_at timestamp with time zone,
    done_by uuid,
    last_reminder text,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT todos_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT todos_note_check CHECK ((length(note) <= 5000)),
    CONSTRAINT todos_title_check CHECK (((length(title) >= 1) AND (length(title) <= 200)))
);

CREATE TABLE public.transactions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    budget_id uuid NOT NULL,
    category_id uuid,
    created_by uuid,
    type text NOT NULL,
    amount numeric(14,2) NOT NULL,
    booked_at date NOT NULL,
    title text DEFAULT ''::text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    tags text[] DEFAULT '{}'::text[] NOT NULL,
    source text DEFAULT 'manual'::text NOT NULL,
    recurring_id uuid,
    asset_type text,
    asset_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    income_kind text DEFAULT 'other'::text NOT NULL,
    CONSTRAINT transactions_amount_check CHECK ((amount > (0)::numeric)),
    CONSTRAINT transactions_income_kind_check CHECK ((income_kind = ANY (ARRAY['other'::text, 'salary'::text]))),
    CONSTRAINT transactions_income_kind_type_check CHECK (((type = 'income'::text) OR (income_kind = 'other'::text))),
    CONSTRAINT transactions_source_check CHECK ((source = ANY (ARRAY['manual'::text, 'recurring'::text, 'asset'::text, 'import'::text, 'payroll'::text, 'interest'::text, 'transfer'::text, 'invoice'::text, 'cash'::text]))),
    CONSTRAINT transactions_type_check CHECK ((type = ANY (ARRAY['income'::text, 'expense'::text, 'deposit'::text])))
);

CREATE TABLE public.user_roles (
    user_id uuid NOT NULL,
    role_id uuid NOT NULL
);

CREATE TABLE public.users (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    email public.citext NOT NULL,
    password_hash text,
    name text NOT NULL,
    locale text DEFAULT 'de'::text NOT NULL,
    currency text DEFAULT 'EUR'::text NOT NULL,
    timezone text DEFAULT 'Europe/Berlin'::text NOT NULL,
    week_start integer DEFAULT 1 NOT NULL,
    status text DEFAULT 'active'::text NOT NULL,
    totp_secret_enc text,
    totp_enabled boolean DEFAULT false NOT NULL,
    gravatar_enabled boolean DEFAULT false NOT NULL,
    theme text DEFAULT 'system'::text NOT NULL,
    accent text DEFAULT 'indigo'::text NOT NULL,
    failed_logins integer DEFAULT 0 NOT NULL,
    locked_until timestamp with time zone,
    last_login_at timestamp with time zone,
    password_changed_at timestamp with time zone DEFAULT now() NOT NULL,
    force_2fa boolean DEFAULT false NOT NULL,
    expires_at date,
    max_budgets integer,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    deleted_at timestamp with time zone,
    weekly_work_hours numeric(5,2) DEFAULT 40 NOT NULL,
    ui_version text DEFAULT 'v1'::text NOT NULL,
    ui_prefs jsonb DEFAULT '{}'::jsonb NOT NULL,
    background_key text,
    background_updated_at timestamp with time zone,
    ui_choice_seen boolean DEFAULT false NOT NULL,
    no_person boolean DEFAULT false NOT NULL,
    CONSTRAINT users_status_check CHECK ((status = ANY (ARRAY['active'::text, 'locked'::text, 'invited'::text, 'disabled'::text]))),
    CONSTRAINT users_theme_check CHECK ((theme = ANY (ARRAY['system'::text, 'light'::text, 'dark'::text]))),
    CONSTRAINT users_ui_prefs_check CHECK ((jsonb_typeof(ui_prefs) = 'object'::text)),
    CONSTRAINT users_ui_version_check CHECK ((ui_version = ANY (ARRAY['v1'::text, 'v2'::text, 'v3'::text, 'v4'::text]))),
    CONSTRAINT users_week_start_check CHECK ((week_start = ANY (ARRAY[0, 1]))),
    CONSTRAINT users_weekly_work_hours_check CHECK (((weekly_work_hours > (0)::numeric) AND (weekly_work_hours <= (168)::numeric)))
);

CREATE TABLE public.vehicle_images (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    vehicle_id uuid NOT NULL,
    storage_key text NOT NULL,
    original_name text NOT NULL,
    mime text NOT NULL,
    size integer NOT NULL,
    sha256 text NOT NULL,
    caption text DEFAULT ''::text NOT NULL,
    uploaded_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT vehicle_images_caption_check CHECK ((length(caption) <= 200)),
    CONSTRAINT vehicle_images_mime_check CHECK ((mime = ANY (ARRAY['image/png'::text, 'image/jpeg'::text])))
);

CREATE TABLE public.vehicles (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    plate text NOT NULL,
    make_model text NOT NULL,
    status text DEFAULT 'available'::text NOT NULL,
    service_due date,
    note text DEFAULT ''::text NOT NULL,
    cost_amount numeric(14,2),
    cost_interval text,
    cost_budget_id uuid,
    cost_category_id uuid,
    cost_tracking boolean DEFAULT true NOT NULL,
    cost_recurring_id uuid,
    odometer_km integer,
    service_interval_km integer,
    service_due_km integer,
    owner_user_id uuid,
    team_id uuid,
    registered_owner text DEFAULT ''::text NOT NULL,
    first_aid_kit_expires_on date,
    cost_interval_count integer DEFAULT 1 NOT NULL,
    owner_person_id uuid,
    CONSTRAINT vehicles_check CHECK (((cost_amount IS NULL) OR ((cost_interval IS NOT NULL) AND (cost_budget_id IS NOT NULL)))),
    CONSTRAINT vehicles_cost_interval_check CHECK ((cost_interval = ANY (ARRAY['once'::text, 'daily'::text, 'weekly'::text, 'monthly'::text, 'yearly'::text, 'custom'::text]))),
    CONSTRAINT vehicles_cost_interval_count_check CHECK (((cost_interval_count >= 1) AND (cost_interval_count <= 3650))),
    CONSTRAINT vehicles_odometer_km_check CHECK ((odometer_km >= 0)),
    CONSTRAINT vehicles_owner_scope_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT vehicles_registered_owner_check CHECK ((length(registered_owner) <= 100)),
    CONSTRAINT vehicles_service_due_km_check CHECK ((service_due_km >= 0)),
    CONSTRAINT vehicles_service_interval_km_check CHECK ((service_interval_km > 0)),
    CONSTRAINT vehicles_status_check CHECK ((status = ANY (ARRAY['available'::text, 'in_use'::text, 'workshop'::text, 'retired'::text])))
);

CREATE TABLE public.work_entries (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    work_date date NOT NULL,
    hours numeric(5,2) NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    project_id uuid,
    started_at time without time zone,
    ended_at time without time zone,
    break_minutes integer DEFAULT 0 NOT NULL,
    CONSTRAINT work_entries_break_minutes_check CHECK ((break_minutes >= 0)),
    CONSTRAINT work_entries_hours_check CHECK (((hours > (0)::numeric) AND (hours <= (24)::numeric))),
    CONSTRAINT work_entries_note_check CHECK ((length(note) <= 500))
);

CREATE TABLE public.work_projects (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    owner_user_id uuid,
    team_id uuid,
    active boolean DEFAULT true NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT work_projects_check CHECK (((owner_user_id IS NOT NULL) <> (team_id IS NOT NULL))),
    CONSTRAINT work_projects_name_check CHECK (((length(name) >= 1) AND (length(name) <= 100)))
);

CREATE TABLE public.work_timers (
    user_id uuid NOT NULL,
    project_id uuid,
    started_at timestamp with time zone NOT NULL,
    paused_at timestamp with time zone,
    paused_seconds integer DEFAULT 0 NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    CONSTRAINT work_timers_note_check CHECK ((length(note) <= 500)),
    CONSTRAINT work_timers_paused_seconds_check CHECK ((paused_seconds >= 0))
);

ALTER TABLE ONLY public.bug_reports ALTER COLUMN id SET DEFAULT nextval('public.bug_reports_id_seq'::regclass);

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.audit_log
    ADD CONSTRAINT audit_log_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.backups
    ADD CONSTRAINT backups_filename_key UNIQUE (filename);

ALTER TABLE ONLY public.backups
    ADD CONSTRAINT backups_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.budgets
    ADD CONSTRAINT budgets_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.bug_report_comments
    ADD CONSTRAINT bug_report_comments_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.bug_reports
    ADD CONSTRAINT bug_reports_github_issue_number_key UNIQUE (github_issue_number);

ALTER TABLE ONLY public.bug_reports
    ADD CONSTRAINT bug_reports_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.calendar_events
    ADD CONSTRAINT calendar_events_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.categories
    ADD CONSTRAINT categories_budget_id_name_key UNIQUE (budget_id, name);

ALTER TABLE ONLY public.categories
    ADD CONSTRAINT categories_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.fleet_check_items
    ADD CONSTRAINT fleet_check_items_check_id_vehicle_id_key UNIQUE (check_id, vehicle_id);

ALTER TABLE ONLY public.fleet_check_items
    ADD CONSTRAINT fleet_check_items_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.fleet_checks
    ADD CONSTRAINT fleet_checks_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.fleet_groups
    ADD CONSTRAINT fleet_groups_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.fleet_vehicles
    ADD CONSTRAINT fleet_vehicles_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.group_members
    ADD CONSTRAINT group_members_pkey PRIMARY KEY (group_id, user_id);

ALTER TABLE ONLY public.group_roles
    ADD CONSTRAINT group_roles_pkey PRIMARY KEY (group_id, role_id);

ALTER TABLE ONLY public.groups
    ADD CONSTRAINT groups_name_key UNIQUE (name);

ALTER TABLE ONLY public.groups
    ADD CONSTRAINT groups_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.idempotency_keys
    ADD CONSTRAINT idempotency_keys_pkey PRIMARY KEY (user_id, key);

ALTER TABLE ONLY public.interest_payments
    ADD CONSTRAINT interest_payments_budget_id_period_end_key UNIQUE (budget_id, period_end);

ALTER TABLE ONLY public.interest_payments
    ADD CONSTRAINT interest_payments_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_token_hash_key UNIQUE (token_hash);

ALTER TABLE ONLY public.job_runs
    ADD CONSTRAINT job_runs_pkey PRIMARY KEY (name);

ALTER TABLE ONLY public.key_assignments
    ADD CONSTRAINT key_assignments_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.license_types
    ADD CONSTRAINT license_types_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.licenses
    ADD CONSTRAINT licenses_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.note_tag_links
    ADD CONSTRAINT note_tag_links_pkey PRIMARY KEY (note_id, tag_id);

ALTER TABLE ONLY public.note_tags
    ADD CONSTRAINT note_tags_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.notes
    ADD CONSTRAINT notes_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.notification_prefs
    ADD CONSTRAINT notification_prefs_pkey PRIMARY KEY (user_id, kind);

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.password_resets
    ADD CONSTRAINT password_resets_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.password_resets
    ADD CONSTRAINT password_resets_token_hash_key UNIQUE (token_hash);

ALTER TABLE ONLY public.people
    ADD CONSTRAINT people_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.permissions
    ADD CONSTRAINT permissions_key_key UNIQUE (key);

ALTER TABLE ONLY public.permissions
    ADD CONSTRAINT permissions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.person_file_entries
    ADD CONSTRAINT person_file_entries_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.person_files
    ADD CONSTRAINT person_files_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.recovery_codes
    ADD CONSTRAINT recovery_codes_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.recurring_rules
    ADD CONSTRAINT recurring_rules_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.role_permissions
    ADD CONSTRAINT role_permissions_pkey PRIMARY KEY (role_id, permission_id);

ALTER TABLE ONLY public.roles
    ADD CONSTRAINT roles_name_key UNIQUE (name);

ALTER TABLE ONLY public.roles
    ADD CONSTRAINT roles_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_refresh_hash_key UNIQUE (refresh_hash);

ALTER TABLE ONLY public.settings
    ADD CONSTRAINT settings_pkey PRIMARY KEY (key);

ALTER TABLE ONLY public.sport_routes
    ADD CONSTRAINT sport_routes_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.sport_scores
    ADD CONSTRAINT sport_scores_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.team_group_members
    ADD CONSTRAINT team_group_members_pkey PRIMARY KEY (group_id, user_id);

ALTER TABLE ONLY public.team_groups
    ADD CONSTRAINT team_groups_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.team_groups
    ADD CONSTRAINT team_groups_team_id_id_key UNIQUE (team_id, id);

ALTER TABLE ONLY public.team_groups
    ADD CONSTRAINT team_groups_team_id_name_key UNIQUE (team_id, name);

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_pkey PRIMARY KEY (team_id, user_id);

ALTER TABLE ONLY public.team_permissions
    ADD CONSTRAINT team_permissions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.team_ranks
    ADD CONSTRAINT team_ranks_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.team_ranks
    ADD CONSTRAINT team_ranks_position UNIQUE (team_id, "position") DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE ONLY public.team_ranks
    ADD CONSTRAINT team_ranks_team_id_id_key UNIQUE (team_id, id);

ALTER TABLE ONLY public.team_ranks
    ADD CONSTRAINT team_ranks_team_id_name_key UNIQUE (team_id, name);

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT teams_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.todos
    ADD CONSTRAINT todos_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.transactions
    ADD CONSTRAINT transactions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.user_roles
    ADD CONSTRAINT user_roles_pkey PRIMARY KEY (user_id, role_id);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_email_key UNIQUE (email);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.vehicle_images
    ADD CONSTRAINT vehicle_images_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.work_entries
    ADD CONSTRAINT work_entries_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.work_projects
    ADD CONSTRAINT work_projects_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.work_timers
    ADD CONSTRAINT work_timers_pkey PRIMARY KEY (user_id);

CREATE INDEX attachments_transaction_id_idx ON public.attachments USING btree (transaction_id);

CREATE INDEX audit_log_created_at_idx ON public.audit_log USING btree (created_at);

CREATE INDEX budgets_owner_user_id_idx ON public.budgets USING btree (owner_user_id);

CREATE INDEX budgets_team_id_idx ON public.budgets USING btree (team_id);

CREATE INDEX bug_report_comments_report_id_created_at_idx ON public.bug_report_comments USING btree (report_id, created_at);

CREATE INDEX bug_reports_user_created_idx ON public.bug_reports USING btree (user_id, created_at DESC);

CREATE INDEX calendar_events_owner_id_date_idx ON public.calendar_events USING btree (owner_id, date);

CREATE INDEX calendar_events_team_id_idx ON public.calendar_events USING btree (team_id) WHERE (team_id IS NOT NULL);

CREATE INDEX fleet_check_items_vehicle_id_idx ON public.fleet_check_items USING btree (vehicle_id);

CREATE INDEX fleet_checks_team_id_checked_on_idx ON public.fleet_checks USING btree (team_id, checked_on DESC);

CREATE UNIQUE INDEX fleet_groups_team_name ON public.fleet_groups USING btree (team_id, lower(name));

CREATE INDEX fleet_vehicles_group_id_idx ON public.fleet_vehicles USING btree (group_id);

CREATE UNIQUE INDEX fleet_vehicles_team_plate ON public.fleet_vehicles USING btree (team_id, lower(plate)) WHERE active;

CREATE INDEX group_members_user_id_idx ON public.group_members USING btree (user_id);

CREATE INDEX invitations_team_id_idx ON public.invitations USING btree (team_id);

CREATE UNIQUE INDEX key_assignments_key_id_copy_no_idx ON public.key_assignments USING btree (key_id, copy_no) WHERE ((returned_at IS NULL) AND (lost_at IS NULL));

CREATE INDEX key_assignments_key_id_idx ON public.key_assignments USING btree (key_id) WHERE (returned_at IS NULL);

CREATE INDEX key_assignments_person_id_idx ON public.key_assignments USING btree (person_id) WHERE (person_id IS NOT NULL);

CREATE UNIQUE INDEX keys_code_team_unique ON public.keys USING btree (code, team_id) WHERE (team_id IS NOT NULL);

CREATE UNIQUE INDEX keys_code_user_unique ON public.keys USING btree (code, owner_user_id) WHERE (owner_user_id IS NOT NULL);

CREATE INDEX keys_owner_user_idx ON public.keys USING btree (owner_user_id);

CREATE INDEX keys_property_id_idx ON public.keys USING btree (property_id) WHERE (property_id IS NOT NULL);

CREATE INDEX keys_team_idx ON public.keys USING btree (team_id);

CREATE INDEX keys_vehicle_id_idx ON public.keys USING btree (vehicle_id) WHERE (vehicle_id IS NOT NULL);

CREATE INDEX license_types_owner_user_id_idx ON public.license_types USING btree (owner_user_id) WHERE (owner_user_id IS NOT NULL);

CREATE INDEX license_types_team_id_idx ON public.license_types USING btree (team_id) WHERE (team_id IS NOT NULL);

CREATE INDEX licenses_person_id_idx ON public.licenses USING btree (person_id);

CREATE INDEX licenses_type_id_idx ON public.licenses USING btree (type_id);

CREATE INDEX licenses_valid_until_idx ON public.licenses USING btree (valid_until) WHERE ((status = 'valid'::text) AND (valid_until IS NOT NULL));

CREATE INDEX note_tag_links_tag_id_idx ON public.note_tag_links USING btree (tag_id);

CREATE UNIQUE INDEX note_tags_name_unique ON public.note_tags USING btree (lower(name));

CREATE INDEX notes_owner_user_id_idx ON public.notes USING btree (owner_user_id);

CREATE INDEX notes_team_id_idx ON public.notes USING btree (team_id);

CREATE INDEX notifications_user_id_created_at_idx ON public.notifications USING btree (user_id, created_at DESC);

CREATE UNIQUE INDEX notifications_user_id_dedupe_key_idx ON public.notifications USING btree (user_id, dedupe_key) WHERE (dedupe_key IS NOT NULL);

CREATE INDEX password_resets_user_id_idx ON public.password_resets USING btree (user_id);

CREATE UNIQUE INDEX people_user_id_unique ON public.people USING btree (user_id) WHERE (user_id IS NOT NULL);

CREATE INDEX person_file_entries_owner_user_id_idx ON public.person_file_entries USING btree (owner_user_id) WHERE (owner_user_id IS NOT NULL);

CREATE INDEX person_file_entries_person_id_entry_date_idx ON public.person_file_entries USING btree (person_id, entry_date DESC);

CREATE INDEX person_file_entries_team_id_idx ON public.person_file_entries USING btree (team_id) WHERE (team_id IS NOT NULL);

CREATE UNIQUE INDEX person_files_owner ON public.person_files USING btree (owner_user_id, person_id) WHERE (owner_user_id IS NOT NULL);

CREATE UNIQUE INDEX person_files_team ON public.person_files USING btree (team_id, person_id) WHERE (team_id IS NOT NULL);

CREATE INDEX properties_owner_user_idx ON public.properties USING btree (owner_user_id);

CREATE INDEX properties_team_idx ON public.properties USING btree (team_id);

CREATE INDEX recovery_codes_user_id_idx ON public.recovery_codes USING btree (user_id);

CREATE INDEX recurring_rules_budget_id_idx ON public.recurring_rules USING btree (budget_id);

CREATE INDEX recurring_rules_next_run_idx ON public.recurring_rules USING btree (next_run) WHERE active;

CREATE INDEX recurring_rules_pending_recipient_idx ON public.recurring_rules USING btree (recipient_user_id) WHERE ((recipient_user_id IS NOT NULL) AND (recipient_status = 'pending'::text));

CREATE INDEX recurring_rules_recipient_budget_id_idx ON public.recurring_rules USING btree (recipient_budget_id) WHERE (recipient_budget_id IS NOT NULL);

CREATE INDEX role_permissions_permission_id_idx ON public.role_permissions USING btree (permission_id);

CREATE INDEX sessions_user_id_idx ON public.sessions USING btree (user_id) WHERE (revoked_at IS NULL);

CREATE INDEX sport_routes_team_id_idx ON public.sport_routes USING btree (team_id);

CREATE INDEX sport_scores_route_id_duration_ms_idx ON public.sport_scores USING btree (route_id, duration_ms);

CREATE INDEX sport_scores_user_id_idx ON public.sport_scores USING btree (user_id);

CREATE INDEX team_group_members_team_id_user_id_idx ON public.team_group_members USING btree (team_id, user_id);

CREATE INDEX team_members_user_id_idx ON public.team_members USING btree (user_id);

CREATE UNIQUE INDEX team_permissions_group ON public.team_permissions USING btree (group_id, module, scope_id) NULLS NOT DISTINCT WHERE (group_id IS NOT NULL);

CREATE UNIQUE INDEX team_permissions_rank ON public.team_permissions USING btree (rank_id, module, scope_id) NULLS NOT DISTINCT WHERE (rank_id IS NOT NULL);

CREATE INDEX team_permissions_team_id_module_idx ON public.team_permissions USING btree (team_id, module);

CREATE UNIQUE INDEX team_permissions_user ON public.team_permissions USING btree (team_id, user_id, module, scope_id) NULLS NOT DISTINCT WHERE (user_id IS NOT NULL);

CREATE INDEX todos_due_date_idx ON public.todos USING btree (due_date) WHERE ((done_at IS NULL) AND (due_date IS NOT NULL));

CREATE INDEX todos_owner_user_id_idx ON public.todos USING btree (owner_user_id);

CREATE INDEX todos_team_id_idx ON public.todos USING btree (team_id);

CREATE INDEX transactions_budget_id_booked_at_idx ON public.transactions USING btree (budget_id, booked_at);

CREATE INDEX transactions_category_id_idx ON public.transactions USING btree (category_id);

CREATE UNIQUE INDEX transactions_recurring_budget_date_idx ON public.transactions USING btree (recurring_id, budget_id, booked_at) WHERE (recurring_id IS NOT NULL);

CREATE INDEX user_roles_role_id_idx ON public.user_roles USING btree (role_id);

CREATE INDEX vehicle_images_vehicle_id_created_at_idx ON public.vehicle_images USING btree (vehicle_id, created_at);

CREATE INDEX vehicles_owner_person_id_idx ON public.vehicles USING btree (owner_person_id);

CREATE INDEX vehicles_owner_user_idx ON public.vehicles USING btree (owner_user_id);

CREATE UNIQUE INDEX vehicles_plate_team_unique ON public.vehicles USING btree (plate, team_id) WHERE ((team_id IS NOT NULL) AND (status <> 'retired'::text));

CREATE UNIQUE INDEX vehicles_plate_user_unique ON public.vehicles USING btree (plate, owner_user_id) WHERE ((owner_user_id IS NOT NULL) AND (status <> 'retired'::text));

CREATE INDEX vehicles_team_idx ON public.vehicles USING btree (team_id);

CREATE INDEX work_entries_project_id_idx ON public.work_entries USING btree (project_id) WHERE (project_id IS NOT NULL);

CREATE INDEX work_entries_user_date_idx ON public.work_entries USING btree (user_id, work_date DESC);

CREATE INDEX work_projects_owner_idx ON public.work_projects USING btree (owner_user_id);

CREATE INDEX work_projects_team_idx ON public.work_projects USING btree (team_id);

CREATE TRIGGER users_person_insert AFTER INSERT ON public.users FOR EACH ROW WHEN (((new.deleted_at IS NULL) AND (NOT new.no_person))) EXECUTE FUNCTION public.users_person_insert();

CREATE TRIGGER users_person_update AFTER UPDATE OF name, deleted_at, no_person ON public.users FOR EACH ROW WHEN (((old.name IS DISTINCT FROM new.name) OR (old.deleted_at IS DISTINCT FROM new.deleted_at) OR (old.no_person IS DISTINCT FROM new.no_person))) EXECUTE FUNCTION public.users_person_update();

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_transaction_id_fkey FOREIGN KEY (transaction_id) REFERENCES public.transactions(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.backups
    ADD CONSTRAINT backups_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.budgets
    ADD CONSTRAINT budgets_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.budgets
    ADD CONSTRAINT budgets_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.bug_report_comments
    ADD CONSTRAINT bug_report_comments_report_id_fkey FOREIGN KEY (report_id) REFERENCES public.bug_reports(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.bug_report_comments
    ADD CONSTRAINT bug_report_comments_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.bug_reports
    ADD CONSTRAINT bug_reports_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.calendar_events
    ADD CONSTRAINT calendar_events_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.calendar_events
    ADD CONSTRAINT calendar_events_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.categories
    ADD CONSTRAINT categories_budget_id_fkey FOREIGN KEY (budget_id) REFERENCES public.budgets(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.fleet_check_items
    ADD CONSTRAINT fleet_check_items_check_id_fkey FOREIGN KEY (check_id) REFERENCES public.fleet_checks(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.fleet_check_items
    ADD CONSTRAINT fleet_check_items_vehicle_id_fkey FOREIGN KEY (vehicle_id) REFERENCES public.fleet_vehicles(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.fleet_checks
    ADD CONSTRAINT fleet_checks_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.fleet_checks
    ADD CONSTRAINT fleet_checks_done_by_fkey FOREIGN KEY (done_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.fleet_checks
    ADD CONSTRAINT fleet_checks_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.fleet_groups
    ADD CONSTRAINT fleet_groups_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.fleet_vehicles
    ADD CONSTRAINT fleet_vehicles_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.fleet_groups(id) ON DELETE RESTRICT;

ALTER TABLE ONLY public.fleet_vehicles
    ADD CONSTRAINT fleet_vehicles_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.group_members
    ADD CONSTRAINT group_members_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.group_members
    ADD CONSTRAINT group_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.group_roles
    ADD CONSTRAINT group_roles_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.group_roles
    ADD CONSTRAINT group_roles_role_id_fkey FOREIGN KEY (role_id) REFERENCES public.roles(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.idempotency_keys
    ADD CONSTRAINT idempotency_keys_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.interest_payments
    ADD CONSTRAINT interest_payments_budget_id_fkey FOREIGN KEY (budget_id) REFERENCES public.budgets(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.interest_payments
    ADD CONSTRAINT interest_payments_transaction_id_fkey FOREIGN KEY (transaction_id) REFERENCES public.transactions(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_invited_by_fkey FOREIGN KEY (invited_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_rank_id_fkey FOREIGN KEY (rank_id) REFERENCES public.team_ranks(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_role_id_fkey FOREIGN KEY (role_id) REFERENCES public.roles(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.key_assignments
    ADD CONSTRAINT key_assignments_issued_by_user_id_fkey FOREIGN KEY (issued_by_user_id) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.key_assignments
    ADD CONSTRAINT key_assignments_key_id_fkey FOREIGN KEY (key_id) REFERENCES public.keys(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.key_assignments
    ADD CONSTRAINT key_assignments_person_id_fkey FOREIGN KEY (person_id) REFERENCES public.people(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_cost_budget_id_fkey FOREIGN KEY (cost_budget_id) REFERENCES public.budgets(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_cost_category_id_fkey FOREIGN KEY (cost_category_id) REFERENCES public.categories(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_cost_recurring_id_fkey FOREIGN KEY (cost_recurring_id) REFERENCES public.recurring_rules(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_property_id_fkey FOREIGN KEY (property_id) REFERENCES public.properties(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.keys
    ADD CONSTRAINT keys_vehicle_id_fkey FOREIGN KEY (vehicle_id) REFERENCES public.vehicles(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.license_types
    ADD CONSTRAINT license_types_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.license_types
    ADD CONSTRAINT license_types_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.licenses
    ADD CONSTRAINT licenses_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.licenses
    ADD CONSTRAINT licenses_person_id_fkey FOREIGN KEY (person_id) REFERENCES public.people(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.licenses
    ADD CONSTRAINT licenses_type_id_fkey FOREIGN KEY (type_id) REFERENCES public.license_types(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.note_tag_links
    ADD CONSTRAINT note_tag_links_note_id_fkey FOREIGN KEY (note_id) REFERENCES public.notes(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.note_tag_links
    ADD CONSTRAINT note_tag_links_tag_id_fkey FOREIGN KEY (tag_id) REFERENCES public.note_tags(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.notes
    ADD CONSTRAINT notes_archived_by_fkey FOREIGN KEY (archived_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.notes
    ADD CONSTRAINT notes_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.notes
    ADD CONSTRAINT notes_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.notes
    ADD CONSTRAINT notes_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.notes
    ADD CONSTRAINT notes_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.notification_prefs
    ADD CONSTRAINT notification_prefs_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.password_resets
    ADD CONSTRAINT password_resets_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.people
    ADD CONSTRAINT people_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.person_file_entries
    ADD CONSTRAINT person_file_entries_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.person_file_entries
    ADD CONSTRAINT person_file_entries_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.person_file_entries
    ADD CONSTRAINT person_file_entries_person_id_fkey FOREIGN KEY (person_id) REFERENCES public.people(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.person_file_entries
    ADD CONSTRAINT person_file_entries_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.person_file_entries
    ADD CONSTRAINT person_file_entries_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.person_files
    ADD CONSTRAINT person_files_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.person_files
    ADD CONSTRAINT person_files_person_id_fkey FOREIGN KEY (person_id) REFERENCES public.people(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.person_files
    ADD CONSTRAINT person_files_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.person_files
    ADD CONSTRAINT person_files_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_cost_budget_id_fkey FOREIGN KEY (cost_budget_id) REFERENCES public.budgets(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_cost_category_id_fkey FOREIGN KEY (cost_category_id) REFERENCES public.categories(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_cost_recurring_id_fkey FOREIGN KEY (cost_recurring_id) REFERENCES public.recurring_rules(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_responsible_person_id_fkey FOREIGN KEY (responsible_person_id) REFERENCES public.people(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.properties
    ADD CONSTRAINT properties_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.recovery_codes
    ADD CONSTRAINT recovery_codes_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.recurring_rules
    ADD CONSTRAINT recurring_rules_budget_id_fkey FOREIGN KEY (budget_id) REFERENCES public.budgets(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.recurring_rules
    ADD CONSTRAINT recurring_rules_category_id_fkey FOREIGN KEY (category_id) REFERENCES public.categories(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.recurring_rules
    ADD CONSTRAINT recurring_rules_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.recurring_rules
    ADD CONSTRAINT recurring_rules_recipient_budget_id_fkey FOREIGN KEY (recipient_budget_id) REFERENCES public.budgets(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.recurring_rules
    ADD CONSTRAINT recurring_rules_recipient_user_id_fkey FOREIGN KEY (recipient_user_id) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.role_permissions
    ADD CONSTRAINT role_permissions_permission_id_fkey FOREIGN KEY (permission_id) REFERENCES public.permissions(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.role_permissions
    ADD CONSTRAINT role_permissions_role_id_fkey FOREIGN KEY (role_id) REFERENCES public.roles(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.sport_routes
    ADD CONSTRAINT sport_routes_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.sport_routes
    ADD CONSTRAINT sport_routes_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.sport_scores
    ADD CONSTRAINT sport_scores_route_id_fkey FOREIGN KEY (route_id) REFERENCES public.sport_routes(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.sport_scores
    ADD CONSTRAINT sport_scores_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_group_members
    ADD CONSTRAINT team_group_members_team_id_group_id_fkey FOREIGN KEY (team_id, group_id) REFERENCES public.team_groups(team_id, id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_group_members
    ADD CONSTRAINT team_group_members_team_id_user_id_fkey FOREIGN KEY (team_id, user_id) REFERENCES public.team_members(team_id, user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_groups
    ADD CONSTRAINT team_groups_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_rank FOREIGN KEY (team_id, rank_id) REFERENCES public.team_ranks(team_id, id) ON DELETE SET NULL (rank_id);

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_permissions
    ADD CONSTRAINT team_permissions_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_permissions
    ADD CONSTRAINT team_permissions_team_id_group_id_fkey FOREIGN KEY (team_id, group_id) REFERENCES public.team_groups(team_id, id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_permissions
    ADD CONSTRAINT team_permissions_team_id_rank_id_fkey FOREIGN KEY (team_id, rank_id) REFERENCES public.team_ranks(team_id, id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_permissions
    ADD CONSTRAINT team_permissions_team_id_user_id_fkey FOREIGN KEY (team_id, user_id) REFERENCES public.team_members(team_id, user_id) ON DELETE CASCADE;

ALTER TABLE ONLY public.team_ranks
    ADD CONSTRAINT team_ranks_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT teams_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id);

ALTER TABLE ONLY public.todos
    ADD CONSTRAINT todos_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.todos
    ADD CONSTRAINT todos_done_by_fkey FOREIGN KEY (done_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.todos
    ADD CONSTRAINT todos_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.todos
    ADD CONSTRAINT todos_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.transactions
    ADD CONSTRAINT transactions_budget_id_fkey FOREIGN KEY (budget_id) REFERENCES public.budgets(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.transactions
    ADD CONSTRAINT transactions_category_id_fkey FOREIGN KEY (category_id) REFERENCES public.categories(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.transactions
    ADD CONSTRAINT transactions_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.transactions
    ADD CONSTRAINT transactions_recurring_id_fkey FOREIGN KEY (recurring_id) REFERENCES public.recurring_rules(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.user_roles
    ADD CONSTRAINT user_roles_role_id_fkey FOREIGN KEY (role_id) REFERENCES public.roles(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_roles
    ADD CONSTRAINT user_roles_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.vehicle_images
    ADD CONSTRAINT vehicle_images_uploaded_by_fkey FOREIGN KEY (uploaded_by) REFERENCES public.users(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.vehicle_images
    ADD CONSTRAINT vehicle_images_vehicle_id_fkey FOREIGN KEY (vehicle_id) REFERENCES public.vehicles(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_cost_budget_id_fkey FOREIGN KEY (cost_budget_id) REFERENCES public.budgets(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_cost_category_id_fkey FOREIGN KEY (cost_category_id) REFERENCES public.categories(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_cost_recurring_id_fkey FOREIGN KEY (cost_recurring_id) REFERENCES public.recurring_rules(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_owner_person_id_fkey FOREIGN KEY (owner_person_id) REFERENCES public.people(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.vehicles
    ADD CONSTRAINT vehicles_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.work_entries
    ADD CONSTRAINT work_entries_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.work_projects(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.work_entries
    ADD CONSTRAINT work_entries_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.work_projects
    ADD CONSTRAINT work_projects_owner_user_id_fkey FOREIGN KEY (owner_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.work_projects
    ADD CONSTRAINT work_projects_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.work_timers
    ADD CONSTRAINT work_timers_project_id_fkey FOREIGN KEY (project_id) REFERENCES public.work_projects(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.work_timers
    ADD CONSTRAINT work_timers_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

