\* Unchanged native TLA definitions from main 8369166ec8, renamed only.
LegacyActive(arg_member_placement, arg_current_binding_generations, arg_host_bind_phase, arg_host_binding_generations, arg_agent_identity) ==
    IF arg_agent_identity \notin DOMAIN arg_member_placement
    THEN FALSE
    ELSE LET host == arg_member_placement[arg_agent_identity]
         IN IF host \notin DOMAIN arg_host_bind_phase
            THEN FALSE
            ELSE IF arg_host_bind_phase[host] # "Bound"
                 THEN FALSE
                 ELSE IF arg_agent_identity \notin DOMAIN arg_current_binding_generations
                      THEN FALSE
                      ELSE LET generation == arg_current_binding_generations[arg_agent_identity]
                           IN /\ generation > 0
                              /\ host \in DOMAIN arg_host_binding_generations
                              /\ arg_host_binding_generations[host] = generation

LegacyRevoked(arg_member_placement, arg_current_binding_generations, arg_host_bind_phase, arg_confirmed_revocations, arg_agent_identity) ==
    IF arg_agent_identity \notin DOMAIN arg_member_placement
    THEN FALSE
    ELSE LET host == arg_member_placement[arg_agent_identity]
         IN IF arg_agent_identity \notin DOMAIN arg_current_binding_generations
            THEN FALSE
            ELSE LET generation == arg_current_binding_generations[arg_agent_identity]
                 IN /\ generation > 0
                    /\ (IF host \in DOMAIN arg_host_bind_phase THEN arg_host_bind_phase[host] # "Bound" ELSE TRUE)
                    /\ [host_id |-> host, binding_generation |-> generation] \in arg_confirmed_revocations
