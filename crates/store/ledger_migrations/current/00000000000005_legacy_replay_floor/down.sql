UPDATE job_sequence_high_water
SET rejection_floor = MAX(rejection_floor, sequence);
