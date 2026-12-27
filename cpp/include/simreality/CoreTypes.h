#pragma once

// Engine-independent data contract for the Simulated Reality Engine.
// Keep Unreal types (UObject, FVector, UWorld, etc.) out of this header.

#include <algorithm>
#include <cstdint>
#include <map>
#include <string>
#include <vector>

namespace simreality {

using EntityId = std::string;
using DistrictId = std::string;
using SimulationHour = double;

enum class ActionTag {
    InteractionPolite,
    CrimeTheft,
    CrimeAssault,
    CrimeArmedAssault,
    CrimeVandalism,
    // Ghost manifestations are social memories, not criminal evidence.
    GhostSign,
    GhostSound,
    GhostDream,
    // Successful aid is a distinct social signal, not generic politeness.
    SocialAid
};

enum class AgeBand { YoungAdult, Adult, Senior };
enum class Weather { Clear, HeavyRain };
enum class TraumaLevel { Baseline = 0, Anxious = 1, Paranoid = 2, Vigilante = 3 };

struct Description {
    double height_m{0.0};
    double height_uncertainty_m{0.35};
    std::map<std::string, double> jacket_colour_weights{};
    bool masked{false};
    double masked_confidence{0.0};
    // Keep this last: preserving positional field order avoids silent port bugs.
    std::uint32_t observations{1};
};

struct NPCMemory {
    EntityId witness_id{};
    EntityId target_entity_id{}; // Empty means the target is no longer attributable.
    double initial_impact{1.0};
    double retention{1.0};
    SimulationHour timestamp_hour{0.0};
    ActionTag action_tag{ActionTag::InteractionPolite};
    Description description{};
    std::string root_evidence_id{};

    [[nodiscard]] bool is_actionable(double telephone_threshold = 0.6) const noexcept {
        return !target_entity_id.empty() && retention >= telephone_threshold;
    }
};

enum class DailyActivity : std::uint8_t { Home, Commute, Work, Shop, Socialise, Service, Leisure, Sleep };

struct ScheduleEntry { DailyActivity activity{DailyActivity::Sleep}; std::uint8_t start_hour{22}; std::uint8_t end_hour{6}; };

struct NPCBelief {
    EntityId target_entity_id{};
    ActionTag action_tag{ActionTag::InteractionPolite};
    SimulationHour timestamp_hour{0.0};
    double confidence{0.5};
    EntityId source_entity_id{};
    bool directly_observed{false};
    std::uint32_t corroborations{0};
    std::uint32_t contradictions{0};
};

enum class BeliefRevisionReason : std::uint8_t { IndependentEvidence, Contradiction, SourceReliability };
struct BeliefRevision {
    EntityId target_entity_id{};
    ActionTag action_tag{ActionTag::InteractionPolite};
    SimulationHour event_timestamp_hour{0.0};
    double previous_confidence{0.5};
    double revised_confidence{0.5};
    BeliefRevisionReason reason{BeliefRevisionReason::IndependentEvidence};
    EntityId source_entity_id{};
    SimulationHour recorded_hour{0.0};
    double source_reliability{0.5};
    double loyalty_factor{1.0};
    double compassion_factor{1.0};
    double skepticism_factor{1.0};
    double evidence_factor{1.0};
    std::vector<std::string> evidence_claim_ids{};
    std::vector<std::string> evidence_root_ids{};
};

struct NPCDecisionRecord {
    SimulationHour recorded_hour{0.0};
    std::string scenario_id{};
    std::string selected_option_id{};
    double selected_score{0.0};
    std::map<std::string, double> option_scores{};
    std::map<EntityId, double> relationship_snapshot{};
    std::vector<std::string> evidence_claim_ids{};
    std::vector<std::string> evidence_root_ids{};
    double loyalty_bias{0.5};
    double skepticism{0.5};
    double compassion{0.5};
    double fairness_value{0.5};
    double safety_value{0.5};
    double freedom_value{0.5};
    double self_interest_value{0.5};
};

struct NPC {
    EntityId entity_id{};
    AgeBand age_band{AgeBand::Adult};
    double moral_shackle{0.8};
    double desperation_index{0.0};
    TraumaLevel trauma_level{TraumaLevel::Baseline};
    double personal_stress{0.0};
    std::vector<NPCMemory> memories{};
    // Appended to preserve the existing aggregate field order.
    DistrictId district_id{};
    EntityId home_id{};
    EntityId job_id{};
    DailyActivity current_activity{DailyActivity::Sleep};
    std::vector<ScheduleEntry> schedule{};
    std::map<EntityId, double> relationships{};
    std::vector<std::string> goals{};
    double money{100.0};
    double hourly_wage{0.0};
    double daily_rent{0.0};
    double work_hours_today{0.0};
    bool commute_disrupted_today{false};
    std::uint32_t missed_work_days{0};
    double lost_income{0.0};
    double rent_arrears{0.0};
    double social_need{0.25};
    double isolation{0.0};
    // Durable interpretations are separate from raw memories: conflicting accounts
    // can coexist without silently rewriting what the NPC originally witnessed.
    std::vector<NPCBelief> beliefs{};
    // Stable individual tendencies that bias ambiguous second-hand accounts.
    // Values are normalized to [0, 1]; 0.5 is neutral.
    double loyalty_bias{0.5};
    double skepticism{0.5};
    double compassion{0.5};
    // Stable value priorities used when comparing morally competing options.
    double fairness_value{0.5};
    double safety_value{0.5};
    double freedom_value{0.5};
    double self_interest_value{0.5};
    std::vector<BeliefRevision> belief_revision_history{};
    std::vector<NPCDecisionRecord> decision_history{};
};

struct District {
    DistrictId district_id{};
    double overpopulation{0.3};
    double supply_shortage{0.3};
    double weather_severity{0.0};
    double local_corruption{0.2};
    double security_presence{0.5};

    std::uint32_t population{30};
    std::uint32_t capacity{100};
    std::uint32_t days_above_critical{0};
    std::uint32_t days_recovering{0};
    bool scar_active{false};
    double scar_intensity{0.0};
    double shop_stock{1.0};
    double employment_rate{0.65};
    double housing_availability{0.25};
    double transport_reliability{0.8};
    double service_capacity{0.7};
    double cash_circulation{1000.0};
};

struct HousingUnit {
    EntityId unit_id{};
    DistrictId district_id{};
    std::uint32_t capacity{1};
    double daily_rent{10.0};
    double condition{1.0};
};

struct Business {
    EntityId business_id{};
    DistrictId district_id{};
    double stock{100.0};
    double stock_capacity{200.0};
    double cash{1000.0};
    double restock_cost_per_unit{1.0};
    double hourly_wage{12.0};
    std::uint32_t job_slots{4};
    bool open{true};
};

struct OngoingEvent {
    std::string event_id{};
    DistrictId district_id{};
    EntityId actor_id{};
    ActionTag action_tag{ActionTag::InteractionPolite};
    SimulationHour created_hour{0.0};
    double severity{0.0};
    std::vector<EntityId> witness_ids{};
    double investigation_progress{0.0};
    bool resolved{false};
};

enum class InvestigationCaseStatus : std::uint8_t { Open, Closed };
enum class InvestigationJournalKind : std::uint8_t {
    Opened, Assigned, EvidenceCollected, SuspectIdentified, Closed
};

struct InvestigationEvidence {
    std::string root_evidence_id{};
    EntityId source_holder_id{};
    EntityId collected_by_id{};
    std::int64_t collected_tick{0};
    double confidence{0.0};
};

struct InvestigationJournalEntry {
    std::uint64_t sequence{0};
    InvestigationJournalKind kind{InvestigationJournalKind::Opened};
    std::int64_t tick{0};
    EntityId actor_id{};
    EntityId subject_id{};
    std::string evidence_root_id{};
    std::string reason{};
    std::string entry_id{};
    double confidence{0.0};
};

struct InvestigationCase {
    std::string case_id{}; // Authoritative OngoingEvent::event_id.
    EntityId actor_id{};
    EntityId investigator_id{};
    EntityId suspect_id{};
    InvestigationCaseStatus status{InvestigationCaseStatus::Open};
    std::int64_t opened_tick{0};
    std::int64_t closed_tick{-1};
    std::string closure_reason{};
    std::vector<InvestigationEvidence> evidence{};
    std::vector<InvestigationJournalEntry> journal{};
};

struct WorldState {
    std::vector<NPC> npcs{};
    std::vector<District> districts{};
    std::vector<OngoingEvent> ongoing_events{};
    std::vector<Business> businesses{};
    std::vector<HousingUnit> housing_units{};
    std::vector<InvestigationCase> investigation_cases{};
};

} // namespace simreality
