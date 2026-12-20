CREATE TABLE public.items (id integer PRIMARY KEY, value integer DEFAULT 7);
CREATE VIEW public.item_view AS SELECT id AS key, value, value + 1 AS computed FROM public.items;
CREATE VIEW public.nested (renamed, value) AS SELECT key, value FROM public.item_view;

CREATE VIEW public.before_rename AS SELECT id, value FROM public.items;
ALTER VIEW public.before_rename ALTER COLUMN value SET DEFAULT 4;
ALTER VIEW public.before_rename RENAME TO after_rename;
ALTER TABLE public.after_rename RENAME COLUMN value TO amount;
ALTER VIEW public.after_rename SET (security_invoker = true, check_option = local);
ALTER VIEW public.after_rename RESET (security_invoker);
