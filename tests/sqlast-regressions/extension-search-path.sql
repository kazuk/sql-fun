CREATE VIEW project_before_set AS SELECT n FROM update_view;
SET search_path TO extension_internal;
CREATE VIEW project_view AS SELECT n FROM initial_view;
