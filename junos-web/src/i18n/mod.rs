//! Internationalization — UI strings loaded from per-language JSON files.
//!
//! `en.json` and `fr.json` (sibling files) hold the actual strings. They are
//! embedded at compile time via `include_str!`, parsed once on first access,
//! and cached as a `&'static Translations`. Adding a new field means: declare
//! it in the `translations!` invocation below, then add the entry to *both*
//! JSON files. A missing key panics the first time the language is requested.

use std::collections::HashMap;
use std::sync::OnceLock;

// ── Language enum ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Lang {
    #[default]
    En,
    Fr,
}

impl Lang {
    pub fn label(self) -> &'static str {
        match self {
            Self::En => "EN",
            Self::Fr => "FR",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::En => Self::Fr,
            Self::Fr => Self::En,
        }
    }
}

// ── Translations: schema + builder, declared once via macro ─────────────────

macro_rules! translations {
    ($($name:ident),* $(,)?) => {
        // Many entries are declared ahead of the UI that will use them.
        #[allow(dead_code)]
        pub struct Translations {
            $(pub $name: &'static str,)*
        }

        fn build(map: &serde_json::Map<String, serde_json::Value>) -> Translations {
            Translations {
                $($name: leak(map, stringify!($name)),)*
            }
        }
    };
}

translations! {
    connect, disconnect, start, stop, status, disconnected, tab_sky, tab_camera,
    tab_align, tab_devices, tab_indiserver, tab_log, tab_sky_abbr, tab_focus_abbr, tab_imaging_abbr, tab_polar_abbr,
    tab_guide_abbr, tab_scheduler_abbr, tab_mosaic_abbr, tab_mosaic, tab_profiles_abbr, tab_profiles, tab_labels_toggle, profiles_title, profiles_add,
    profiles_edit, profiles_delete, profiles_save, profiles_cancel, profiles_launch, profiles_stop, profiles_active, profiles_mode,
    profiles_mode_local, profiles_mode_remote, profiles_host, profiles_port, profiles_auto_connect, profiles_port_selector, profiles_guiding, profiles_web_manager,
    profiles_remote_drivers, profiles_drivers, profiles_name, profiles_confirm_delete, profiles_confirm_launch, profiles_starting, profiles_empty, profiles_new,
    profiles_name_taken, profiles_guiding_host, profiles_guiding_port,
    no_devices, role_grid_title, all_devices_title, auto_connect_label, none_option, no_mount_assigned, no_camera_assigned, telescope_title,
    focal_length_mm, aperture_mm, guide_scope_title, guide_focal_length_mm, guide_aperture_mm, connection, connected_label, connect_existing,
    start_local, running, stopped, no_drivers, search_drivers, selected_label, save_profile, load_profile,
    profile_name, delete_label, profiles, profile_modified, no_log_entries, toggle_controls, sky_section, objects_section,
    settings_section, stars_checkbox, names_checkbox, constellations, grid, eq_grid, fov, all_dso,
    galaxies, open_clusters, globular_clusters, nebulae, planetary_nebulae, supernova_remnants, galaxy_clusters, dark_nebulae, mag_limit,
    fl_mm, follow_mount, location_section, latitude_label, longitude_label, set_location_btn, get_location_btn, location_needs_mount, goto_btn,
    now, reset, goto_here, cancel, search_placeholder, ecliptic, zenith, solar_system,
    solve_marker, solved_image, solved_image_opacity, slew_trail, cursor, info_close, body_sun, body_moon, body_mercury, body_venus,
    body_mars, body_jupiter, body_saturn, body_uranus, body_neptune, mag_label, size_label, phase_label,
    type_label, kind_star, kind_galaxy, kind_open_cluster, kind_globular, kind_nebula, kind_planetary, kind_snr,
    kind_galaxy_cluster, kind_dark_nebula, kind_planet, kind_moon, kind_sun, goto_and_align, goto_align_btn, align_btn, align_iteration,
    align_error, align_target, align_solved, align_abort, align_accuracy, align_exposure, align_idle, align_defaults_title,
    align_max_iterations, save_defaults_btn, tab_polar_align, pa_direction, pa_east, pa_west, pa_rotation, pa_exposure,
    pa_start, pa_abort, pa_refresh, pa_step, pa_az_error, pa_alt_error, pa_total, pa_idle,
    no_camera, exposing, exposing_prefix, s_remaining, idle, duration_s_label, gain, offset,
    bin, expose_btn, abort_btn, parameters, frame, cooling, temp, cooler_on,
    cooler_off, target, set_btn, preview, sequence, path, object, no_sequence_items,
    type_col, progress, dur_s, add_btn, frame_light, frame_dark, frame_bias, frame_flat,
    seq_start, seq_pause, seq_resume, seq_abort, seq_clear, seq_flat_panel_on, seq_flat_intensity, seq_close_dust_cap,
    seq_target_adu, seq_flat_duration, seq_flat_manual, seq_adu_tolerance, solver_settings, index_dir_label, scale_low_label, scale_high_label, timeout_label, downsample_label, solve_radius_label,
    save_btn, mount_label, camera_label, host_label, port_label, indiserver_label, tab_mount, mount_park,
    mount_unpark, mount_abort, mount_sync_to_pole, mount_slew_rate, mount_motion_hold, mount_hour_angle, mount_time_to_meridian, mount_pier_side,
    mount_time_to_flip, mount_flip_due, mount_auto_flip, mount_flip_delay, mount_flip_autofocus, mount_past_meridian, meridian, tab_focus,
    focus_start, focus_abort, focus_measure_hfr, focus_position, focus_hfr, focus_stars, focus_step_size, focus_num_steps,
    focus_algorithm, focus_star_detect, focus_curve_fit, focus_tolerance, focus_idle, focus_log, focus_curve, focus_move_to,
    focus_step_in, focus_step_out, focus_focuser_label, focus_max_iter, focus_backlash, focus_sep_profile,
    tab_filter_wheel, fw_device, fw_current_filter, fw_move_to, fw_config_title, fw_filter_name,
    fw_target_adu, fw_flat_exposure, fw_panel_intensity, fw_focus_offset, fw_save_config, tab_guide, tab_scheduler, hide_tabs,
    show_tabs, tab_imaging, tab_files, tab_mount_abbr, files_title, files_no_selection, files_raw_header, files_breadcrumb_root,
    files_capture_basics, files_optical, files_astrometry, files_filename, files_size, files_mtime, files_exposure, files_gain,
    files_binning, files_frame_type, files_filter, files_target, files_focal, files_pixel_size, files_temp, files_ra,
    files_dec, files_fov, files_rotation, files_plate_solved, files_parent, files_loading, files_error, files_empty_dir,
    livestack_title, livestack_start, livestack_stop, livestack_settings, livestack_state, livestack_frames, livestack_snr, livestack_align_method, livestack_stack_method, livestack_low_sigma, livestack_high_sigma, livestack_calc_snr, livestack_apply, livestack_latest, livestack_no_state, mount_title, mount_coords_section, mount_ra_jnow, mount_dec_jnow,
    mount_ra_j2000, mount_dec_j2000, mount_az, mount_alt, mount_ha, mount_pier_west, mount_pier_east, mount_pier_unknown,
    mount_status_idle, mount_status_moving, mount_status_slewing, mount_status_tracking, mount_status_parking, mount_status_parked, mount_status_error, mount_goto_section, mount_ra_input,
    mount_dec_input, mount_target_input, mount_j2000_label, mount_goto_btn, mount_goto_target_btn, mount_sync_btn, mount_park_btn, mount_unpark_btn,
    mount_abort_btn, mount_tracking_on, mount_tracking_off, mount_meridian_flip, mount_autopark, mount_no_device, cardinal_n, cardinal_e,
    cardinal_s, cardinal_w, zenith_mark, solved_mark, overlay_lst, overlay_fov, overlay_center, overlay_alt,
    overlay_az, overlay_mount, overlay_mount_none, overlay_camera_angle, overlay_frame, overlay_frame_solved, overlay_frame_saved,
    overlay_frame_nominal, overlay_frame_mismatch, overlay_time_offset, overlay_cursor, ra_label, dec_label,
    jnow_label, j2000_label, yes, no, focus_actions_section, focus_manual_section, focus_settings_section, focus_header_focuser,
    focus_header_hfr, focus_header_position, focus_header_temperature, focus_capture_btn, focus_loop_btn, focus_reset_frame, focus_step_label, focus_in_btn,
    focus_out_btn, focus_no_frame, focus_stars_toggle, focus_settings_not_loaded,
    focus_axis_hfr_px, focus_axis_position, focus_axis_sample, focus_chart_mode_position, focus_chart_mode_index, focus_chart_caption, focus_chart_best, focus_chart_min, focus_chart_waiting, focus_overlay_stars, focus_overlay_median, focus_overlay_kstars_hfr, focus_overlay_scale_note, focus_unit_px, focus_unit_preview_px,
    imaging_camera, imaging_temp, imaging_cooler, imaging_sensor, imaging_progress,
    imaging_frame_exposure, imaging_seq_remaining, imaging_overall_remaining, imaging_log_label,
    imaging_cooler_on_val, imaging_cooler_off_val, imaging_toggle_preview_title, imaging_hide_preview, imaging_show_preview, imaging_no_frame, imaging_capture_controls, imaging_collapse_all,
    imaging_expand_all, imaging_actions, imaging_cooling, imaging_exposure, imaging_frame, imaging_gain_iso, imaging_filter, imaging_target,
    imaging_job_temperature, imaging_target_c, imaging_set, imaging_sequence_queue, imaging_add_job, imaging_empty_queue, imaging_remove_job, imaging_clear_confirm, imaging_queue_locked, imaging_queue_done, imaging_file_saved, imaging_file_loaded, imaging_file_save_failed, imaging_file_load_failed,
    imaging_one_shot, imaging_add_exposure, imaging_send_sequence, imaging_sequence_editor, imaging_job_detail, imaging_close, imaging_view_fullres,
    imaging_frames, imaging_remaining, imaging_editor, imaging_load, imaging_save, imaging_start, imaging_stop,
    imaging_histogram, imaging_hist_median, imaging_hist_mean, imaging_hist_saturated, imaging_hist_log_title,
    imaging_hist_display, imaging_hist_display_title, imaging_hist_adu_title, imaging_hist_mode, imaging_hist_mode_title,
    imaging_hist_range, imaging_hist_snr_title, imaging_hist_clip_low, imaging_hist_clip_high, imaging_hist_clip_low_title,
    imaging_hist_clip_high_title, imaging_hist_more_title,
    imaging_hist_sky, imaging_hist_sky_title, imaging_hist_stretch, imaging_hist_stretch_title, imaging_hist_clip,
    imaging_hist_clip_title,
    field_exposure_s,
    field_frame_type, field_count, field_delay_s, field_bin_x, field_bin_y, field_format, field_encoding, field_gain,
    field_offset, field_iso, field_filter, field_filter_none, field_target_name, field_directory, field_enforce_temp, field_job_temp_c, seq_dest_folder, seq_duplicate, seq_delete, seq_move_up, seq_move_down, seq_more, seq_binning, seq_total, seq_frame_unit, seq_frames_unit, seq_no_change, seq_err_values,
    seq_limits, seq_limits_none, seq_limits_hint, seq_limits_from_ekos, seq_refocus_every, seq_refocus_temp, seq_refocus_flip, seq_hfr_check, seq_guide_abort, seq_guide_start, seq_err_limits, seq_sum_every, seq_sum_flip, seq_sum_guide, seq_sum_start, seq_dither, seq_dither_guide, seq_dither_every, seq_dither_off,
    seq_end, seq_end_leave, seq_end_panel_off, seq_end_open_cap, seq_end_saving, seq_end_hint, seq_end_failed, seq_err_end, seq_then_runs,
    pa_enabled_label,
    pa_pre_start, pa_rotation_deg_label, pa_mount_speed_label, pa_manual_slew_label, pa_start_btn_long, pa_stop_btn_long, pa_capture_solve, pa_running,
    pa_abort_short, pa_manual_rotation_section, pa_manual_rotate_instr, pa_rotation_done, pa_refresh_correct, pa_exposure_s_label, pa_algorithm_label, pa_original,
    pa_updated, pa_total_label, pa_az_label_long, pa_alt_label_long, pa_start_refresh, pa_stop_refresh, pa_algo_plate_solve, pa_algo_move_star,
    pa_algo_move_star_calc, pa_speed_max, pa_adjust_mount, guide_guider_label, guide_rms, guide_connected, guide_actions, guide_settings_button, guide_settings_title, guide_essentials, guide_ra_dec_corrections,
    guide_calibration, guide_dither, guide_algorithms, guide_backend, guide_backend_note, guide_phd2, guide_linguider, guide_advanced, guide_gpg,
    guide_start, guide_capture, guide_loop, guide_clear_cal, guide_capture_loop_note, guide_dither_note, guide_internal, guide_phd2_label,
    guide_linguider_label, guide_host, guide_port, guide_f_exposure, guide_f_delay, guide_f_gain, guide_f_binning, guide_f_tracking_box,
    guide_f_dark_frame, guide_f_subframe, guide_f_auto_star, guide_f_stream, guide_f_ra_guiding, guide_f_east_pulses, guide_f_west_pulses, guide_f_dec_guiding,
    guide_f_north_pulses, guide_f_south_pulses, guide_f_iterations, guide_f_pulse_duration, guide_f_max_move, guide_f_two_axis, guide_f_auto_box_size, guide_f_dec_backlash,
    guide_f_reset_each_start, guide_f_reuse_cal, guide_f_reverse_dec_flip, guide_f_dither_enabled, guide_f_dither_amount, guide_f_dither_frames, guide_f_dither_settle_thr, guide_f_dither_settle_t,
    guide_f_dither_timeout, guide_f_dither_max_iter, guide_f_dither_one_pulse, guide_f_dither_fail_abort, guide_f_dither_no_guiding, guide_f_dither_no_guide_pulse, guide_f_detection, guide_f_ra_pulse_algo,
    guide_f_dec_pulse_algo, guide_f_ra_kp, guide_f_ra_ki, guide_f_ra_min_pulse, guide_f_ra_max_pulse, guide_f_ra_hysteresis, guide_f_dec_kp, guide_f_dec_ki,
    guide_f_dec_min_pulse, guide_f_dec_max_pulse, guide_f_dec_hysteresis, guide_f_max_drms, guide_f_max_hfr, guide_f_lost_star_to, guide_f_cal_timeout, guide_f_sep_min,
    guide_f_sep_max_ref, guide_f_save_log, guide_f_use_guide_head, guide_f_invent_star, guide_f_latest_checks, guide_f_accuracy_thr, guide_f_gpg_period, guide_f_gpg_estimate_period,
    guide_f_gpg_dark, guide_f_gpg_dark_interval, guide_f_gpg_p_weight, guide_f_gpg_se0_length, guide_f_gpg_se0_signal, guide_f_gpg_pk_length, guide_f_gpg_pk_signal, guide_f_gpg_se1_length,
    guide_f_gpg_se1_signal, guide_f_gpg_points_approx, guide_f_gpg_min_periods_inf, guide_f_gpg_min_periods_period, mosaic_planner_title, mosaic_target_field, mosaic_target_label, mosaic_target_placeholder,
    mosaic_picking, mosaic_repick, mosaic_pick_sky, mosaic_grid_label, mosaic_overlap_label, mosaic_pa_label, mosaic_cam_no_fov, mosaic_kstars_fov_note, mosaic_capture_seq,
    mosaic_filter_col, mosaic_exp_col, mosaic_count_col, mosaic_filter_placeholder, mosaic_add_filter, mosaic_step_track, mosaic_step_focus, mosaic_step_align,
    mosaic_step_guide, mosaic_output, mosaic_output_dir, mosaic_output_placeholder, mosaic_send_scheduler, mosaic_err_no_center, mosaic_err_no_frames, mosaic_err_no_fov, mosaic_scheduler_opts,
    // Mosaic tab — redesigned layout, sky pick banner
    mosaic_no_center, mosaic_clear_center, mosaic_pick_hint, mosaic_cols, mosaic_rows, mosaic_tile_unit, mosaic_tiles_unit,
    sched_title, sched_job_singular, sched_job_plural, sched_status_idle, sched_status_running, sched_status_paused, sched_status_unknown, sched_status_startup, sched_status_shutdown, sched_status_loading, sched_status_aborted, sched_state_idle,
    sched_state_evaluating, sched_state_scheduled, sched_state_active, sched_state_error, sched_state_aborted, sched_state_invalid, sched_state_complete, sched_stage_slewing,
    sched_stage_slew_done, sched_stage_focusing, sched_stage_focus_done, sched_stage_aligning, sched_stage_align_done, sched_stage_reslewing, sched_stage_reslew_done, sched_stage_post_focus,
    sched_stage_post_focus_done, sched_stage_guiding, sched_stage_guide_done, sched_stage_capturing, sched_stage_done, sched_jobs_section, sched_refresh_jobs, sched_no_jobs, sched_log_title, sched_log_empty,
    sched_col_name, sched_col_coords, sched_col_state, sched_col_alt, sched_col_progress, sched_col_start, sched_col_end, sched_remove_job,
    sched_btn_start, sched_btn_stop, sched_btn_resume, sched_paused_note, sched_settings_section, sched_greedy, sched_remember_progress, sched_reschedule_error, sched_scripts_section, sched_startup_legend,
    sched_enable_startup, sched_pre_script, sched_post_script, sched_shutdown_legend, sched_enable_shutdown, sched_apply_scripts, sched_add_job_section, sched_target_label,
    sched_target_placeholder, sched_search_catalog, sched_not_found, sched_ra_label, sched_dec_label, sched_min_alt, sched_moon_sep, sched_pa_label,
    sched_constraints_legend, sched_moon_max_alt, sched_twilight, sched_horizon,
    sched_steps_legend, sched_step_track, sched_step_focus, sched_step_align, sched_step_guide, sched_start_when, sched_cond_asap, sched_cond_at_time,
    sched_complete_when, sched_cond_seq, sched_cond_repeat, sched_cond_loop, sched_cond_finish_at, sched_times_unit, sched_seq_label, sched_seq_col_type,
    sched_seq_col_filter, sched_seq_col_exp, sched_seq_col_count, sched_add_frame, sched_clear_btn, sched_add_job_btn, sched_settings_btn, sched_err_ra, sched_err_dec,
    sched_err_frames, sched_err_save_sequence, sched_err_flat_adu, sched_err_flat_encoding, sched_split_calib,
    // Scheduler tab — redesigned add-job sheet
    sched_err_name, sched_conditions_legend, sky_add_scheduler, sky_create_mosaic, sky_scheduler_jobs,
    // Scheduler tab — altitude tonight chart
    sched_alt_title, sched_alt_hint, sched_alt_peak, sched_alt_below, sched_alt_dawn, sched_alt_no_slot, sched_alt_moon,
    sched_alt_ref, sched_alt_ref_end, sched_alt_ref_auto, sched_alt_ref_time, sched_alt_ref_note,
    apps_section, apps_kstars, apps_phd2, apps_junos_guider, apps_launch, apps_stop, apps_restart,
    apps_confirm_restart, apps_running, apps_stopped,
    apps_host, apps_poweroff, apps_reboot, apps_confirm_poweroff, apps_confirm_reboot, apps_poweroff_sent, apps_reboot_sent,
    // Files tab v2 — browser controls, file actions, livestacker extras.
    files_sort_name, files_sort_date, files_sort_size, files_sort_asc, files_sort_desc, files_filter_all,
    files_filter_images, files_filter_fits, files_filter_jpg, files_filter_placeholder, files_refresh, files_download,
    files_rename, files_delete, files_copy_path, files_confirm_delete, files_rename_prompt, files_section_browser,
    files_section_preview, files_path_copied, files_open_in_files, files_reveal_captures, files_action_menu,
    files_resolve_slew, files_resolve_slew_confirm, files_resolve_slew_sent, files_resolve_slew_fail,
    livestack_section_alignment, livestack_section_stacking, livestack_section_rejection,
    livestack_section_postprocess, livestack_section_calibration, livestack_num_in_mem, livestack_weighting,
    livestack_downscale, livestack_post_process, livestack_sharpen, livestack_denoise, livestack_deconv,
    livestack_master_dark, livestack_master_flat, livestack_gradient, livestack_open_output, livestack_open_input, livestack_align_plate_solve, livestack_align_none,
    livestack_stack_mean, livestack_stack_sigma, livestack_stack_windsor, livestack_stack_imagemm,
    livestack_downscale_none, livestack_downscale_x2, livestack_downscale_x3, livestack_downscale_x4,
    livestack_weighting_equal, livestack_weighting_hfr, livestack_weighting_stars, livestack_reset,
    livestack_min_snr, livestack_max_snr, livestack_compact_label, livestack_waiting,
    // Imaging tab — the live stack card, button and Start chain.
    livestack_button, livestack_source, livestack_mode_auto, livestack_mode_sequence, livestack_mode_loop, livestack_restarted, livestack_mkdir_failed, livestack_snr_range,
    files_subtab_preview, files_subtab_controls, files_subtab_settings, files_folder_hint, files_close_preview,
    files_prev, files_next, files_render_failed, files_section_file, focus_param_exposure, focus_param_binning, focus_param_iso, focus_param_iterations,
    focus_param_max_step, focus_param_max_travel, focus_param_initial_step, focus_param_auto_star,
    focus_param_suspend_guiding, focus_param_use_full_field,
    focus_param_mask, focus_mask_none, focus_mask_ring, focus_mask_mosaic,
    focus_param_ring_inner, focus_param_ring_outer, focus_param_mosaic_tile, focus_param_mosaic_space,
    mount_solve_section, mount_solve_capture, mount_solve_stop, mount_solve_load_fits,
    mount_solve_params, mount_solve_status, mount_solve_pa, mount_solve_pixscale,
    mount_solve_solved_at, mount_solve_no_solution, mount_solve_params_capture,
    mount_solve_params_solver, mount_solve_params_astrometry, mount_solve_post_action,
    mount_solve_post_sync, mount_solve_post_slew, mount_solve_post_nothing,
    mount_solve_use_scale, mount_solve_use_position, mount_solve_apply,
    mount_solve_binning, mount_solve_filter, mount_solve_iso, mount_solve_gain,
    mount_solve_dark_frame, mount_solve_settling_ms, mount_solve_solver_source,
    mount_solve_solver_local, mount_solve_solver_remote, mount_solve_rotator_threshold,
    mount_solve_rotator_control, mount_solve_solver_type, mount_solve_solver_profile,
    mount_solver_type_internal, mount_solver_type_astrometry, mount_solver_type_astap,
    mount_solver_type_watney, mount_solver_type_online,
    // Plate-solve process overlay (Mount tab)
    mount_solve_process, mount_solve_timeline, mount_solve_log, mount_solve_no_log,
    mount_solve_download, mount_settings,
    // Guide tab — new actions (refresh, bulk-save, log export)
    guide_refresh_settings, guide_save_calibration, guide_export_log,
    // Guide tab — redesigned layout
    guide_btn_start, guide_btn_stop, guide_connect_phd2, guide_phd2_already_connected, guide_drift_title, guide_target_title, guide_no_drift, guide_total,
    // Guide tab — drift plot marks (both backends)
    guider_marker_dither, guider_marker_settle_begin, guider_marker_settled, guider_marker_settle_failed,
    guider_marker_star_lost, guider_marker_cal_done, guider_marker_paused, guider_marker_resumed,
    // Guide tab — junos-guider native mode (header, footer, frame, numbers)
    guider_state_stopped, guider_state_looping, guider_state_selected, guider_state_calibrating,
    guider_state_guiding, guider_state_lostlock, guider_state_paused, guider_settling, guider_via_ekos,
    guider_btn_loop, guider_btn_autoselect, guider_btn_guide, guider_btn_dither, guider_btn_pause,
    guider_btn_resume, guider_btn_stop, guider_hint_capture_active, guider_hint_stop_aborts_capture,
    guider_no_frame, guider_tap_again, guider_show_graph, guider_show_frame, guider_peak, guider_snr,
    guider_hfd, guider_rms_hint,
    // Guide tab — junos-guider star profile
    guider_profile_title, guider_profile_no_star, guider_profile_hint, guider_btn_deselect, guider_mass,
    guider_fwhm, guider_saturated,
    // Guide tab — junos-guider equipment and profiles
    guider_equipment_title, guider_profile, guider_profiles_title, guider_profile_name, guider_profile_new,
    guider_profile_rename, guider_profile_delete, guider_profile_import, guider_profile_export,
    guider_tap_to_confirm, guider_role_camera, guider_role_mount, guider_role_aux, guider_role_ao,
    guider_role_rotator, guider_connect_all, guider_disconnect_all, guider_connecting, guider_scale_unknown,
    guider_indi_title, guider_indi_host, guider_indi_port, guider_devices_title, guider_gear_locked,
    guider_indi_scanning, guider_indi_found, guider_indi_refresh, guider_indi_choose, guider_indi_other,
    guider_indi_not_listed, guider_indi_list,
    guider_camera_title, guider_cam_ccd, guider_cam_ccd_main, guider_cam_ccd_guide, guider_cam_binning,
    guider_cam_subframes, guider_cam_pixel_size, guider_cam_sat_by_adu, guider_cam_sat_adu,
    guider_cam_timeout, guider_cam_gain, guider_cam_cooler, guider_cam_force_video, guider_cam_force_exposure,
    guider_optics_title, guider_focal_length, guider_pixel_scale, guider_manual_pointing_title,
    guider_manual_pointing_hint, guider_manual_pointing_incomplete, guider_latitude, guider_longitude,
    guider_ra_hours, guider_dec_deg, guider_pier_side, guider_apply, guider_clear,
    // Guide tab — junos-guider algorithms
    guider_tools_title, guider_algorithms_title, guider_ao_x, guider_ao_y, guider_algo,
    guider_algo_hysteresis, guider_algo_aggression, guider_algo_min_move, guider_algo_slope_weight,
    guider_algo_aggressiveness, guider_algo_fast_switch, guider_algo_prediction_gain,
    guider_algo_control_gain, guider_algo_period, guider_algo_compute_period, guider_algo_points,
    guider_algo_periods_inference, guider_algo_periods_estimation, guider_algo_se0_length,
    guider_algo_se0_sigvar, guider_algo_per_length, guider_algo_per_sigvar, guider_algo_se1_length,
    guider_algo_se1_sigvar, guider_algo_noreset, guider_algo_exp_factor, guider_algo_param,
    guider_algo_advanced, guider_algo_reset, guider_mount_title, guider_max_ra, guider_max_dec,
    guider_dec_guide_mode, guider_dec_off, guider_dec_auto, guider_dec_north, guider_dec_south,
    guider_dec_comp, guider_assume_ortho, guider_flip_dec, guider_stop_slewing, guider_hires_encoders,
    guider_backlash_title, guider_blc_enabled, guider_blc_pulse, guider_blc_floor, guider_blc_ceiling,
    guider_calibration_title, guider_cal_step, guider_cal_distance, guider_smart_min_move,
    guider_smart_min_move_hint, guider_harmonic_preset,
    // Guide tab — junos-guider calibration
    guider_cal_review, guider_cal_none, guider_cal_ra_angle, guider_cal_ra_rate, guider_cal_ra_parity,
    guider_cal_dec_angle, guider_cal_dec_rate, guider_cal_dec_parity, guider_cal_ortho,
    guider_cal_declination, guider_cal_image_scale, guider_cal_when, guider_cal_last_issue,
    guider_cal_clear_which, guider_cal_both, guider_cal_flip, guider_cal_recalibrate, guider_calstep_title,
    guider_calstep_speed, guider_calstep_steps, guider_calstep_need_fl, guider_calstep_need_px,
    guider_manual_cal_title, guider_manual_cal_hint, guider_manual_cal_ra_rate, guider_manual_cal_dec_rate,
    guider_manual_cal_incomplete,
    // Guide tab — junos-guider settings, manual pulses, lock shift
    guider_settings_title, guider_exposure_title, guider_exposure_auto, guider_auto_min, guider_auto_max,
    guider_auto_snr, guider_time_lapse, guider_var_delay, guider_var_delay_short, guider_var_delay_long,
    guider_noise_title, guider_noise, guider_noise_none, guider_noise_mean, guider_noise_median,
    guider_star_title, guider_search_region, guider_min_snr, guider_min_hfd, guider_max_hfd,
    guider_mass_change, guider_mass_change_pct, guider_tolerate_jumps, guider_tolerate_jumps_px,
    guider_multistar, guider_multistar_subframes, guider_settle_failed, guider_downsample, guider_downsample_auto, guider_fast_recenter, guider_sticky_lock,
    guider_dither_title, guider_dither_random, guider_dither_spiral, guider_dither_ra_only,
    guider_dither_scale, guider_settle_note, guider_dither_amount, guider_settle_px, guider_settle_time,
    guider_settle_timeout, guider_ao_title, guider_ao_samples, guider_ao_bump_pct, guider_ao_bump_steps,
    guider_ao_bump_dither, guider_ao_settle_boost, guider_server_title, guider_allow_recal,
    guider_imglog_title, guider_imglog_enabled, guider_imglog_rel, guider_imglog_rel_thresh, guider_imglog_px,
    guider_imglog_px_thresh, guider_imglog_dropped, guider_imglog_autoselect, guider_export_settings,
    guider_pulses_title, guider_pulses_busy, guider_steps, guider_lock_shift_title, guider_lock_shift_enable,
    guider_lock_shift_limit, guider_lock_shift_note,
    // Guide tab — secondary tools: star-cross, lock, bookmarks, meridian flip, calibration
    // assistant, comet training, image logger series, defect map refine, static PA, drift align
    guider_sct_title, guider_sct_hint, guider_sct_pulse_size, guider_sct_pulse_count, guider_nudge_title,
    guider_nudge_step, guider_lock_restore, guider_bookmarks_title, guider_bookmarks_none,
    guider_bookmark_lock, guider_bookmark_star, guider_pierflip_title, guider_pierflip_hint,
    guider_pierflip_next, guider_pierflip_restart, guider_hour_angle, guider_ca_title, guider_ca_hint,
    guider_ca_current, guider_ca_target, guider_ca_offset, guider_ca_recommended, guider_ca_load,
    guider_ca_save, guider_ca_single_side, guider_slew, guider_ca_calibrate, guider_comet_training,
    guider_imglog_next_n, guider_bpm_stats, guider_pa_auto, guider_pa_manual, guider_pa_ref_star,
    guider_pa_flip, guider_pa_pos1, guider_pa_pos2, guider_pa_pos3, guider_pa_rotation, guider_pa_alt,
    guider_pa_az, guider_pa_circle, guider_pa_adjust,
    // Polar align — reset-view button, redesigned tab
    pa_reset_view, pa_settings, pa_no_frame, pa_meridian_warn, pa_step_adjust, pa_refresh_failed,
    // Guide tab — junos-guider tools card, darks and bad-pixel map sheet
    guider_tools, guider_darks_title, guider_darks_status, guider_darks_library_covers,
    guider_darks_no_library, guider_darks_use, guider_bpm_loaded, guider_bpm_none, guider_bpm_use,
    guider_darks_library, guider_darks_min_exp, guider_darks_max_exp, guider_darks_count,
    guider_darks_new_library, guider_darks_build, guider_darks_cover_scope, guider_bpm_title,
    guider_bpm_exposure, guider_bpm_count, guider_bpm_build, guider_bpm_aggressiveness, guider_bpm_hot,
    guider_bpm_cold, guider_bpm_save,
    // Guide tab — junos-guider Guiding Assistant sheet
    guider_ga_title, guider_ga_status, guider_ga_start_time, guider_ga_exposure, guider_ga_star_mass,
    guider_ga_elapsed, guider_ga_samples, guider_ga_hf_motion, guider_ga_ra_rms, guider_ga_dec_rms,
    guider_ga_total_rms, guider_ga_other_motion, guider_ga_ra_peak, guider_ga_dec_peak,
    guider_ga_ra_peak_peak, guider_ga_ra_drift, guider_ga_ra_max_drift, guider_ga_drift_exposure,
    guider_ga_dec_drift, guider_ga_backlash, guider_ga_pa_error, guider_ga_recommendations, guider_ga_apply,
    guider_ga_applied, guider_ga_measure_backlash, guider_ga_wait, guider_ga_wait_blt, guider_ga_seconds_left,
    guider_ga_wait_cancel, guider_ga_wait_accept, guider_ga_open, guider_ga_start, guider_ga_close,
    guider_ga_review, guider_ga_no_history,
    // Guide tab — junos-guider polar tools sheet (drift, static, drift align)
    guider_pa_title, guider_pa_tool, guider_pa_tab_drift, guider_pa_tab_static, guider_pa_tab_drift_align,
    guider_pa_drift_instructions, guider_pa_hemisphere, guider_pa_north, guider_pa_south, guider_pa_mirror,
    guider_pa_applies_on_open, guider_pa_elapsed, guider_pa_alpha, guider_pa_offset, guider_pa_error,
    guider_pa_open, guider_pa_close, guider_pa_static_hint, guider_pa_rotate, guider_pa_mark,
    guider_pa_drift_align_hint, guider_pa_drift,
    // Guide tab — junos-guider logs sheet and alerts
    guider_logs_title, guider_logs_alerts, guider_logs_files, guider_logs_clear, guider_logs_refresh,
    guider_logs_no_alerts, guider_logs_none, guider_logs_tail, guider_logs_download,
    // Rig (optical-train) manager — section in the Profiles tab
    rig_section, rig_add_train, rig_offline_hint, rig_no_trains, rig_train_name,
    rig_role_mount, rig_role_camera, rig_role_scope, rig_role_guider,
    rig_role_focuser, rig_role_filter, rig_role_rotator, rig_reducer,
    rig_new_train, rig_edit_train, rig_confirm_delete_train,
    rig_scopes_section, rig_add_scope, rig_no_scopes, rig_scope_model,
    rig_scope_vendor, rig_scope_type, rig_scope_fl, rig_scope_aperture,
    rig_new_scope, rig_edit_scope, rig_confirm_delete_scope,
    rig_modules_section, rig_module_capture, rig_module_focus, rig_module_guide,
    rig_module_align, rig_module_mount, rig_apply_config,
    // Devices tab (INDI control panel)
    dev_select_device, dev_loading_props, dev_no_properties, dev_messages_title,
    // Framing assistant (Sky tab)
    framing_toggle, framing_title, framing_focal_length, framing_pixel_size,
    framing_sensor_wh, framing_rotation, framing_load_preview, framing_loading,
    framing_load_error,
    sky_framing, framing_target, framing_grid, framing_overlap, framing_pa,
    framing_center, framing_ra, framing_dec, framing_tile_fov, framing_total_fov,
    framing_send_mosaic, framing_reload, framing_no_fov,
    framing_src_skymap, framing_order, framing_tiles, framing_no_skymap, framing_src_none,
    framing_nudge, framing_step, framing_fit, framing_zoom_in, framing_zoom_out,
    framing_rotate_ccw, framing_rotate_cw, framing_field, framing_cols, framing_rows,
    framing_hint,
    // Scheduler startup/shutdown queue editor
    sched_q_edit, sched_q_custom_path, sched_q_slot_pre_startup, sched_q_slot_post_startup, sched_q_slot_pre_shutdown,
    sched_q_slot_post_shutdown, sched_q_name, sched_q_title, sched_q_start_from, sched_q_preset_empty,
    sched_q_preset_startup, sched_q_preset_shutdown, sched_q_add_step, sched_q_move_up, sched_q_move_down,
    sched_q_remove_step, sched_q_no_steps, sched_q_if_no_device, sched_q_fail_skip, sched_q_fail_continue,
    sched_q_fail_abort, sched_q_devices_note, sched_q_device_warning, sched_q_foreign_note, sched_q_script_name,
    sched_q_script_body, sched_q_script_path, sched_q_script_loading, sched_q_step_dome_unpark, sched_q_step_dome_park,
    sched_q_step_mount_unpark, sched_q_step_mount_park, sched_q_step_dustcap_unpark, sched_q_step_dustcap_park,
    sched_q_step_camera_cool, sched_q_step_camera_warm, sched_q_step_camera_warm_passive, sched_q_step_delay,
    sched_q_step_script, sched_q_step_script_ext, sched_q_step_unknown, sched_q_p_wait_timeout, sched_q_p_target_temperature,
    sched_q_p_tolerance, sched_q_p_ramp_slope, sched_q_p_ramp_threshold, sched_q_p_max_wait_time,
    sched_q_p_delay_seconds, sched_q_p_timeout, sched_q_save_assign, sched_q_saving, sched_q_delete,
    sched_q_confirm_overwrite, sched_q_confirm_delete, sched_q_err_name, sched_q_err_reserved, sched_q_err_no_steps,
    sched_q_err_device_slot, sched_q_err_range, sched_q_err_script_name, sched_q_err_script_dup,
    sched_q_err_shebang, sched_q_err_script_path, sched_q_err_loading, sched_q_err_no_server,
    sched_q_confirm_overwrite_script,
    // Scheduler › Startup & shutdown sub-tab, custom INDI steps, snippets
    sched_sub_procedures, sched_proc_open, sched_proc_pre_startup, sched_proc_post_startup,
    sched_proc_pre_shutdown, sched_proc_post_shutdown, sched_proc_ekos_start, sched_proc_jobs,
    sched_proc_ekos_stop, sched_proc_no_devices, sched_proc_none, sched_proc_steps, sched_proc_custom,
    sched_proc_pick, sched_proc_intro, sched_q_none, sched_q_back, sched_q_grp_mount, sched_q_grp_dome,
    sched_q_grp_cap, sched_q_grp_camera, sched_q_grp_indi, sched_q_grp_other, sched_q_step_indi_set,
    sched_q_step_indi_wait, sched_q_indi_set, sched_q_indi_wait, sched_q_indi_device, sched_q_indi_property,
    sched_q_indi_element, sched_q_indi_kind, sched_q_indi_value, sched_q_indi_wait_done, sched_q_indi_offline,
    sched_q_indi_pick, sched_q_indi_choice, sched_q_indi_now, sched_q_indi_press, sched_q_indi_turns_on, sched_q_indi_type_names, sched_q_indi_from_device,
    sched_q_kind_number, sched_q_kind_text, sched_q_kind_switch, sched_q_kind_light, sched_q_kind_state,
    sched_q_cond_eq, sched_q_cond_ne, sched_q_cond_gt, sched_q_cond_lt, sched_q_cond_ge, sched_q_cond_le,
    sched_q_cond_within, sched_q_cond_contains, sched_q_cond_starts, sched_q_on_fail, sched_q_fail_next,
    sched_q_p_retries, sched_q_p_margin, sched_q_native_note, sched_q_err_indi_incomplete,
    sched_q_err_indi_value, sched_q_err_unknown_queue, sched_q_snippet, sched_q_snip_wait,
    sched_q_snip_webhook, sched_q_snip_notify, sched_q_snip_indi, sched_q_snip_wait_file, sched_q_snip_log,
    sched_q_snip_ping,
    layers, layer_sky, layer_grids, layer_dso, layer_gear, layer_star_names, layer_con_names,
    layer_skymap, layer_skymap_brightness, layer_milky_way, layer_milky_way_opacity, time_live, time_back, time_forward, time_play, time_pause, time_dusk, time_dawn, time_no_night, time_date, time_hour, target_point, center_here,
    plan_title, plan_group_schedules, plan_group_sequences, plan_group_queues, plan_group_scripts,
    plan_empty_schedules, plan_empty_sequences, plan_empty_queues, plan_empty_scripts, plan_no_match,
    plan_schedule, plan_profile, plan_follower, plan_procedures, plan_on, plan_off, plan_at, plan_repeat,
    plan_frames, plan_tasks, plan_no_tasks, plan_device, plan_source, plan_unreadable, plan_load_schedule,
    plan_load_sequence, plan_offline, plan_confirm_load_schedule, plan_confirm_load_sequence, plan_sent,
    plan_loaded_schedule, plan_loaded_sequence, plan_load_failed, plan_no_reply, plan_no_path,
    plan_confirm_delete_schedule, plan_confirm_delete_sequence, plan_confirm_delete_queue,
    plan_confirm_delete_script, plan_save_schedule, plan_save_name, plan_save, plan_saving, plan_save_hint,
    plan_confirm_overwrite, plan_saved, plan_nothing_written, plan_no_home,
    // Targets tab
    tab_targets, targets_night, targets_start, targets_end, targets_dusk, targets_dawn, targets_now,
    targets_moon_up, targets_moon_down, targets_moon_all_night, targets_sort_best, targets_sort_alt,
    targets_sort_moon, targets_sort_size, targets_sort_time, targets_sort_mag, targets_search,
    targets_filters, targets_categories, targets_bands, targets_bands_hint, targets_constellation,
    targets_all_constellations, targets_limits, targets_max_mag, targets_min_size, targets_min_alt,
    targets_min_moon, targets_min_time, targets_weights, targets_weights_hint, targets_w_alt, targets_w_time,
    targets_w_moon, targets_w_bright, targets_w_size, targets_show_more, targets_empty, targets_loading,
    targets_count, targets_peak_title, targets_moon_title, targets_time_title, targets_score_title,
    targets_at_start, targets_peak, targets_above, targets_moon_dist, targets_moon_below,
    targets_wavelengths, targets_band_rgb, targets_band_rgb_short, targets_strength_1, targets_strength_2,
    targets_strength_3, targets_adv_broadband, targets_adv_broadband_ha, targets_adv_ha, targets_adv_dual,
    targets_adv_oiii, targets_adv_mixed, targets_adv_unknown, targets_show_sky, targets_goto,
    targets_below_horizon, lite_mode_label, lite_mode_hint,
    layer_horizon, sky_horizon_mask, sky_horizon_regions_none, sky_horizon_new, sky_horizon_edit,
    sky_horizon_hint, sky_horizon_name, sky_horizon_undo, sky_horizon_clear, sky_horizon_save,
    sky_horizon_need_points, sky_horizon_offline, sky_horizon_disabled, horizon_behind, horizon_goto_anyway,
    targets_above_mask, chart_masked,
    fw_slot, fw_exposure, fw_autofocus, fw_lock,
    fw_lock_none, fw_lock_help, fw_flat_sync_focus, fw_build_offsets,
    fw_unsaved, fw_no_table, fw_err_label_empty, fw_err_label_dup,
    fw_move_busy, fw_steps, mount_solve_use_current_filter, bfo_title,
    bfo_run, bfo_stop, bfo_save, bfo_back,
    bfo_ref_filter, bfo_adapt_focus, bfo_selected, bfo_runs,
    bfo_current_offset, bfo_af_runs, bfo_average, bfo_new_offset,
    bfo_save_row, bfo_phase_idle, bfo_phase_running, bfo_phase_stopped,
    bfo_phase_done, bfo_ref_hint, bfo_rerun_desktop, bfo_af_failed_desktop,
    bfo_multi_wheel, bfo_no_wheel, bfo_saved, bfo_focus_locked,
    abins_advice_away, abins_advice_nearer, abins_advice_none, abins_backfocus, abins_cannot_start, abins_switch_mosaic, abins_cfz,
    abins_col_dticks, abins_col_fit, abins_col_solution, abins_col_stars, abins_col_tile, abins_curve_fit,
    abins_datapoints, abins_details, abins_eta_locked, abins_geometry, abins_max_adj, abins_mode,
    abins_mode_push, abins_mode_relative, abins_no_plate, abins_no_result, abins_not_ok, abins_opt_centres,
    abins_pitch, abins_plate_3, abins_plate_4, abins_plate_hint, abins_plate_no_tilt, abins_plate_present,
    abins_plate_type, abins_pos_bottom, abins_pos_left, abins_pos_lower_left, abins_pos_lower_right,
    abins_pos_right, abins_pos_top, abins_pos_upper_left, abins_pos_upper_right, abins_position, abins_radius,
    abins_reason_adaptive_running, abins_reason_adjust_running, abins_reason_autofocus_running,
    abins_reason_bfo_running, abins_reason_camera_not_connected, abins_reason_curve_quadratic,
    abins_reason_focuser_not_absolute, abins_reason_focuser_not_connected, abins_reason_inspector_running,
    abins_reason_loop_running, abins_reason_mask_not_mosaic, abins_reason_no_camera, abins_reason_no_focuser,
    abins_reason_not_linear1pass, abins_reason_unknown, abins_ref, abins_result_section, abins_results_not_ok,
    abins_results_ok, abins_rotation, abins_run, abins_screw, abins_sel_all, abins_sel_inner, abins_sel_outer,
    abins_settings_not_loaded, abins_settings_section, abins_start, abins_state_aborted, abins_state_complete,
    abins_state_idle, abins_state_running, abins_steps, abins_table, abins_thread, abins_tile_map,
    abins_tile_map_hint, abins_tile_selection, abins_tilt, abins_tilt_diag, abins_tilt_lr, abins_tilt_plate,
    abins_tilt_tb, abins_time, abins_title, abins_total_tilt, abins_train, abins_turns, abins_warn_datapoints,
    abins_warn_mismatch, abins_warn_offsets,
    abins_reanalysed, abins_reanalysed_hint, abins_excluded, abins_exclude, abins_include,
    abins_exclude_hint, abins_reanalyse_off, abins_rerr_running, abins_rerr_no_result, abins_rerr_refused,
    abins_curves, abins_curves_hint,
    abins_sensor, abins_sensor_hint, abins_profile_lr, abins_profile_tb,
    abins_direction, abins_dir_push, abins_dir_back, abins_image_l, abins_image_r, abins_sensor_rear,
    abins_camera_top, abins_plate_view, abins_plate_cw, abins_plate_ccw,
    abins_todo, abins_todo_hint, abins_next, abins_optional, abins_do_fix_data, abins_do_centre,
    abins_do_step_size, abins_do_screws, abins_do_tilt, abins_do_no_backfocus, abins_do_no_tilt, abins_do_rerun, abins_do_all_good,
    abins_history, abins_history_hint, abins_history_tilt, abins_history_prev, abins_history_clear,
    // Guide tab — junos-guider with Ekos
    guider_connect_ekos, guider_ekos_autostar_warning, guider_cal_ekos_reset_note,
    // Guide tab — Ekos settings, Use junos guider
    guider_use_junos_guider, guider_use_junos_note, guider_restart_profile,
    guider_pier_unknown, guider_frame_alt, guider_unknown_error, guider_ga_banner, guider_ga_banner_open,
    // Scheduler › Junos mode
    jsched_mode_kstars, jsched_mode_junos, jsched_junos_busy, jsched_kstars_busy, jsched_run_idle,
    jsched_run_running, jsched_run_waiting, jsched_run_suspended, jsched_run_paused, jsched_run_safe_parked,
    jsched_run_stopped, jsched_link_kstars, jsched_link_online, jsched_link_guider, jsched_btn_start,
    jsched_btn_pause, jsched_btn_resume, jsched_btn_stop, jsched_btn_stop_confirm, jsched_refused,
    jsched_alerts, jsched_ack, jsched_no_jobs, jsched_calibration, jsched_enabled, jsched_attempt,
    jsched_recovering, jsched_why_not, jsched_why_invalid, jsched_why_library, jsched_why_library_scan, jsched_why_cooling,
    jsched_why_profile_unknown, jsched_why_other_profile,
    jsched_why_kstars_away, jsched_why_ekos_offline, jsched_why_too_late, jsched_why_too_early, jsched_why_no_site,
    jsched_why_daylight, jsched_why_below_alt, jsched_why_horizon, jsched_why_moon, jsched_why_guider_away,
    jsched_why_sky_window, jsched_why_sky_wait, jsched_why_dawn, jsched_reason_restart_wait,
    jsched_reason_restart_paused, jsched_reason_restart_timeout, jsched_reason_kstars_scheduler,
    jsched_reason_user_stop, jsched_reason_user_pause, jsched_reason_wait_online, jsched_reason_browser_stop,
    jsched_reason_outside_stop, jsched_reason_park_failed, jsched_reason_step_failed, jsched_reason_abort_streak,
    jsched_reason_browser_park, jsched_reason_mount_parked, jsched_reason_mount_error, jsched_reason_dialog,
    jsched_reason_all_done, jsched_reason_dawn, jsched_reason_night_over, jsched_reason_waiting, jsched_reason_filler,
    jsched_detail_retry_wait, jsched_detail_parking, jsched_detail_park_wait, jsched_detail_waiting, jsched_detail_preparing,
    jsched_detail_cap_opening, jsched_detail_capture_stopping, jsched_detail_capture_loading, jsched_detail_capture_starting,
    jsched_detail_capture_aborted, jsched_detail_done, jsched_detail_unparking, jsched_detail_settling,
    jsched_detail_slewing, jsched_detail_goto_sent, jsched_detail_align_slewing, jsched_detail_guide_stopping,
    jsched_detail_guide_clearing, jsched_detail_guider_away, jsched_detail_guider_connecting,
    jsched_detail_guider_stopping, jsched_detail_capture_dithering, jsched_detail_capture_reguiding,
    jsched_cooldown_until, jsched_aborts, jsched_reset_job,
    jsched_reset_hint, jsched_skip_job, jsched_skip_hint, jsched_job_idle, jsched_job_waiting,
    jsched_job_running, jsched_job_paused, jsched_job_cooldown, jsched_job_aborted, jsched_job_error,
    jsched_job_skipped, jsched_job_done, jsched_step_unpark, jsched_step_track, jsched_step_align,
    jsched_step_focus, jsched_step_guide, jsched_step_capture, jsched_step_park, jsched_step_open_cap,
    jsched_step_wait, jsched_issue_job_id, jsched_issue_job_id_duplicate, jsched_issue_job_id_reserved, jsched_issue_rig_missing,
    jsched_issue_rig_duplicate, jsched_issue_no_capture, jsched_issue_needs_target, jsched_issue_no_frames,
    jsched_issue_frame_count, jsched_issue_frame_exposure, jsched_issue_sky_flat_alone,
    jsched_issue_sky_flat_adu, jsched_issue_after_guide, jsched_issue_open_cap_no_cap,
    // Scheduler › Junos mode: job editor, steps and policies, rigs, settings
    jsched_edit_job, jsched_job_light, jsched_job_name, jsched_job_id, jsched_rig, jsched_rigs,
    jsched_settings, jsched_dark, jsched_dark_hint, jsched_start_after, jsched_end_before,
    jsched_delete_confirm, jsched_steps_title, jsched_steps_defaults_hint, jsched_use_defaults, jsched_policy,
    jsched_policy_default, jsched_policy_own, jsched_retries, jsched_retry_delay, jsched_backoff,
    jsched_timeout, jsched_timeout_hint, jsched_recovery, jsched_recovery_hint, jsched_rec_none,
    jsched_rec_add, jsched_rec_guide_recal, jsched_on_fail, jsched_fail_continue, jsched_fail_continue_hint,
    jsched_fail_abort_job, jsched_fail_abort_job_hint, jsched_fail_park_wait, jsched_fail_park_wait_hint,
    jsched_fail_stop, jsched_fail_stop_hint, jsched_on_guide_lost, jsched_on_guide_lost_hint, jsched_apply,
    jsched_rows_title, jsched_row_temp, jsched_flat_panel, jsched_flat_wall, jsched_flat_sky,
    jsched_flat_sky_hint, jsched_rig_new, jsched_rig_profile, jsched_rig_camera, jsched_rig_cap,
    jsched_rig_shutter, jsched_rig_shutter_ask, jsched_rig_shutter_yes, jsched_rig_shutter_no,
    jsched_rig_cooler_timeout, jsched_rig_guider, jsched_rig_guider_ekos, jsched_rig_guider_junos,
    jsched_rig_guider_ekos_hint, jsched_rig_dither_every, jsched_rig_dither_px, jsched_rig_ra_only,
    jsched_rig_settle_px, jsched_rig_settle_time, jsched_rig_settle_timeout, jsched_rig_in_use,
    jsched_set_night, jsched_set_light_sun, jsched_set_dawn_sun, jsched_set_park_at_end, jsched_set_aborts,
    jsched_set_max_aborts, jsched_set_max_consecutive, jsched_set_library, jsched_set_filler,
    jsched_set_filler_hint, jsched_filler_job, jsched_set_library_dir, jsched_set_darks, jsched_set_bias, jsched_set_max_age,
    jsched_set_temp_tol, jsched_lib_today, jsched_lib_days, jsched_lib_not_scanned, jsched_lib_complete, jsched_lib_missing_n,
    jsched_lib_sets_n, jsched_lib_details, jsched_lib_scanning, jsched_lib_rescan, jsched_lib_missing, jsched_lib_nothing_missing,
    jsched_lib_old, jsched_lib_sets, jsched_lib_empty, jsched_lib_hint, jsched_lib_add_job, jsched_lib_update_job,
    // Scheduler › Junos mode: job card actions
    jsched_reset_confirm, jsched_reset_active, jsched_unskip_job, jsched_unskip_hint, jsched_enabled_active_hint,
    jsched_save_busy, jsched_library_rows_hint, jsched_set_zero_hint,
    // Scheduler › Junos mode: refusals, a job's last error
    jsched_ref_stale_rev, jsched_ref_running_job, jsched_ref_job_active, jsched_ref_not_running, jsched_ref_not_paused,
    jsched_ref_already_running, jsched_ref_no_job, jsched_ref_bad_plan, jsched_ref_bad_action, jsched_ref_not_aborted,
    jsched_issue_wall_flat_before_light, jsched_reason_night_over_while_away, jsched_reason_restart_park, jsched_err_no_response, jsched_err_timeout,
    jsched_err_guide_lost, jsched_err_slew_rejected, jsched_err_mount_error, jsched_err_guider_connect,
    jsched_err_capture_aborted, jsched_err_settle_failed, jsched_err_parked, jsched_err_mount_parked,
    jsched_err_guider_link, jsched_err_guide_refused, jsched_err_guide_aborted, jsched_err_focus_failed,
    jsched_err_focus_aborted, jsched_err_flip_failed, jsched_err_flip_stuck, jsched_err_cooler_timeout,
    jsched_err_cap_alert, jsched_err_camera_stall, jsched_err_calibration_failed, jsched_err_align_failed,
    jsched_err_align_aborted, jsched_err_no_target, jsched_err_load_no_reply, jsched_err_load_failed,
    jsched_err_guider_gone, jsched_err_recovery_failed, jsched_err_frames_left, jsched_err_library_no_progress,
    jsched_err_ekos_guiding,
}

// ── Loader ───────────────────────────────────────────────────────────────────

const EN_JSON: &str = include_str!("en.json");
const FR_JSON: &str = include_str!("fr.json");

fn leak(map: &serde_json::Map<String, serde_json::Value>, key: &str) -> &'static str {
    let s = map
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("i18n: missing or non-string key {key:?}"));
    Box::leak(s.to_owned().into_boxed_str())
}

fn parse(json: &str) -> Translations {
    let value: serde_json::Value = serde_json::from_str(json).expect("i18n json failed to parse");
    let obj = value
        .as_object()
        .expect("i18n json must be a top-level object");
    build(obj)
}

pub fn t(lang: Lang) -> &'static Translations {
    static EN: OnceLock<Translations> = OnceLock::new();
    static FR: OnceLock<Translations> = OnceLock::new();
    match lang {
        Lang::En => EN.get_or_init(|| parse(EN_JSON)),
        Lang::Fr => FR.get_or_init(|| parse(FR_JSON)),
    }
}

// ── Constellation name translations (FR only) ────────────────────────────────

pub fn constellation_name(abbr: &str, lang: Lang) -> Option<&'static str> {
    match lang {
        Lang::En => None,
        Lang::Fr => fr_constellations().get(abbr).copied(),
    }
}

fn fr_constellations() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let value: serde_json::Value =
            serde_json::from_str(FR_JSON).expect("fr.json failed to parse");
        let table = value
            .get("__constellations__")
            .and_then(|v| v.as_object())
            .expect("fr.json: missing \"__constellations__\" object");
        table
            .iter()
            .map(|(k, v)| {
                let v = v
                    .as_str()
                    .unwrap_or_else(|| panic!("fr.json: constellations[{k:?}] not a string"));
                let k_s: &'static str = Box::leak(k.clone().into_boxed_str());
                let v_s: &'static str = Box::leak(v.to_owned().into_boxed_str());
                (k_s, v_s)
            })
            .collect()
    })
}
