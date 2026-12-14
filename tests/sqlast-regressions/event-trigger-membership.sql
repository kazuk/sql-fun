CREATE DOMAIN public.event_trigger AS integer;
CREATE FUNCTION public.event_trigger_callback_wrong_type() RETURNS public.event_trigger
    LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION public.event_trigger_callback_defaulted(integer DEFAULT 0)
    RETURNS integer LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION public.event_trigger_callback() RETURNS pg_catalog.event_trigger
    LANGUAGE plpgsql AS 'BEGIN END';
CREATE EVENT TRIGGER "Kept Trigger" ON ddl_command_end
    WHEN TAG IN ('create table') EXECUTE FUNCTION public.event_trigger_callback();
CREATE EVENT TRIGGER removed_trigger ON sql_drop
    EXECUTE FUNCTION public.event_trigger_callback();
ALTER EXTENSION lo ADD EVENT TRIGGER "Kept Trigger";
ALTER EXTENSION lo DROP EVENT TRIGGER "Kept Trigger";
ALTER EXTENSION lo ADD EVENT TRIGGER removed_trigger;
DROP EXTENSION lo;
CREATE EVENT TRIGGER before_rename ON sql_drop
    EXECUTE FUNCTION public.event_trigger_callback();
ALTER EXTENSION cube ADD EVENT TRIGGER before_rename;
ALTER EVENT TRIGGER before_rename RENAME TO bound_trigger;
CREATE EVENT TRIGGER temporary_trigger ON sql_drop
    EXECUTE FUNCTION public.event_trigger_callback();
DROP EVENT TRIGGER temporary_trigger;
