#include "simreality/WorldPersistence.h"

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cctype>
#include <cstdint>
#include <istream>
#include <limits>
#include <ostream>
#include <set>
#include <sstream>
#include <tuple>
#include <stdexcept>
#include <string>
#include <utility>

namespace simreality {
namespace {

bool has_non_whitespace(const std::string& value) {
    return std::any_of(value.begin(), value.end(), [](unsigned char character) {
        return std::isspace(character) == 0;
    });
}

constexpr std::array<char, 8> kMagicV5{{'S', 'R', 'E', 'C', 'O', 'R', 'E', '5'}};
constexpr std::array<char, 8> kMagicV6{{'S', 'R', 'E', 'C', 'O', 'R', 'E', '6'}};
constexpr std::array<char, 8> kMagicV7{{'S', 'R', 'E', 'C', 'O', 'R', 'E', '7'}};
constexpr std::array<char, 8> kMagicV8{{'S', 'R', 'E', 'C', 'O', 'R', 'E', '8'}};
constexpr std::array<char, 8> kMagicV9{{'S', 'R', 'E', 'C', 'O', 'R', 'E', '9'}};
constexpr std::array<char, 8> kMagicV10{{'S', 'R', 'E', 'C', 'O', 'R', 'E', 'A'}};
constexpr std::array<char, 8> kMagicV11{{'S', 'R', 'E', 'C', 'O', 'R', 'E', 'B'}};
constexpr std::array<char, 8> kMagicV12{{'S', 'R', 'E', 'C', 'O', 'R', 'E', 'C'}};
constexpr std::array<char, 8> kMagicV13{{'S', 'R', 'E', 'C', 'O', 'R', 'E', 'D'}};
constexpr std::array<char, 8> kMagicV14{{'S', 'R', 'E', 'C', 'O', 'R', 'E', 'E'}};
constexpr std::uint32_t kMaxCollectionItems = 1'000'000;
constexpr std::uint32_t kMaxStringBytes = 16U * 1024U * 1024U;
static_assert(sizeof(double) == sizeof(std::uint64_t));
static_assert(std::numeric_limits<double>::is_iec559);

void write_u8(std::ostream& out, std::uint8_t value) {
    out.put(static_cast<char>(value));
    if (!out) throw std::runtime_error("failed writing world snapshot");
}

void write_u32(std::ostream& out, std::uint32_t value) {
    for (unsigned int i = 0; i < 4; ++i) {
        write_u8(out, static_cast<std::uint8_t>((value >> (i * 8U)) & 0xffU));
    }
}

void write_u64(std::ostream& out, std::uint64_t value) {
    for (unsigned int i = 0; i < 8; ++i) {
        write_u8(out, static_cast<std::uint8_t>((value >> (i * 8U)) & 0xffU));
    }
}

void write_count(std::ostream& out, std::size_t count) {
    if (count > kMaxCollectionItems) {
        throw std::length_error("world snapshot collection exceeds item limit");
    }
    write_u32(out, static_cast<std::uint32_t>(count));
}

void write_double(std::ostream& out, double value) {
    if (!std::isfinite(value)) throw std::invalid_argument("cannot save non-finite world value");
    write_u64(out, std::bit_cast<std::uint64_t>(value));
}

void write_string(std::ostream& out, const std::string& value) {
    if (value.size() > kMaxStringBytes) {
        throw std::length_error("world snapshot string exceeds size limit");
    }
    write_u32(out, static_cast<std::uint32_t>(value.size()));
    out.write(value.data(), static_cast<std::streamsize>(value.size()));
    if (!out) throw std::runtime_error("failed writing world snapshot string");
}

std::uint8_t read_u8(std::istream& in) {
    const int value = in.get();
    if (value == std::char_traits<char>::eof()) {
        throw std::runtime_error("unexpected end of world snapshot");
    }
    return static_cast<std::uint8_t>(value);
}

std::uint32_t read_u32(std::istream& in) {
    std::uint32_t value = 0;
    for (unsigned int i = 0; i < 4; ++i) {
        value |= static_cast<std::uint32_t>(read_u8(in)) << (i * 8U);
    }
    return value;
}

std::uint64_t read_u64(std::istream& in) {
    std::uint64_t value = 0;
    for (unsigned int i = 0; i < 8; ++i) {
        value |= static_cast<std::uint64_t>(read_u8(in)) << (i * 8U);
    }
    return value;
}

double read_double(std::istream& in) {
    const double value = std::bit_cast<double>(read_u64(in));
    if (!std::isfinite(value)) throw std::runtime_error("snapshot contains a non-finite value");
    return value;
}

std::string read_string(std::istream& in) {
    const std::uint32_t size = read_u32(in);
    if (size > kMaxStringBytes) throw std::length_error("snapshot string exceeds size limit");
    std::string value(size, '\0');
    in.read(value.data(), static_cast<std::streamsize>(size));
    if (!in) throw std::runtime_error("unexpected end of world snapshot string");
    return value;
}

std::uint32_t read_count(std::istream& in) {
    const std::uint32_t count = read_u32(in);
    if (count > kMaxCollectionItems) {
        throw std::length_error("snapshot collection exceeds item limit");
    }
    return count;
}

template <typename Enum>
Enum read_enum(std::istream& in, std::uint8_t max_value, const char* name) {
    const std::uint8_t value = read_u8(in);
    if (value > max_value) throw std::runtime_error(std::string("invalid ") + name);
    return static_cast<Enum>(value);
}

void write_description(std::ostream& out, const Description& value) {
    write_double(out, value.height_m);
    write_double(out, value.height_uncertainty_m);
    write_count(out, value.jacket_colour_weights.size());
    for (const auto& [colour, weight] : value.jacket_colour_weights) {
        write_string(out, colour);
        write_double(out, weight);
    }
    write_u8(out, value.masked ? 1U : 0U);
    write_double(out, value.masked_confidence);
    write_u32(out, value.observations);
}

Description read_description(std::istream& in) {
    Description value;
    value.height_m = read_double(in);
    value.height_uncertainty_m = read_double(in);
    const std::uint32_t colours = read_count(in);
    for (std::uint32_t i = 0; i < colours; ++i) {
        const std::string colour = read_string(in);
        const double weight = read_double(in);
        if (!value.jacket_colour_weights.emplace(colour, weight).second) {
            throw std::runtime_error("duplicate jacket colour in snapshot");
        }
    }
    const std::uint8_t masked = read_u8(in);
    if (masked > 1U) throw std::runtime_error("invalid masked flag");
    value.masked = masked != 0U;
    value.masked_confidence = read_double(in);
    value.observations = read_u32(in);
    return value;
}

void write_memory(std::ostream& out, const NPCMemory& value) {
    write_string(out, value.witness_id);
    write_string(out, value.target_entity_id);
    write_double(out, value.initial_impact);
    write_double(out, value.retention);
    write_double(out, value.timestamp_hour);
    write_u8(out, static_cast<std::uint8_t>(value.action_tag));
    write_description(out, value.description);
    write_string(out, value.root_evidence_id);
}

NPCMemory read_memory(std::istream& in, std::uint32_t version) {
    NPCMemory value;
    value.witness_id = read_string(in);
    value.target_entity_id = read_string(in);
    value.initial_impact = read_double(in);
    value.retention = read_double(in);
    value.timestamp_hour = read_double(in);
    value.action_tag = read_enum<ActionTag>(in, 8U, "action tag");
    value.description = read_description(in);
    if (version >= 12U) value.root_evidence_id = read_string(in);
    return value;
}

void write_npc(std::ostream& out, const NPC& value) {
    write_string(out, value.entity_id);
    write_u8(out, static_cast<std::uint8_t>(value.age_band));
    write_double(out, value.moral_shackle);
    write_double(out, value.desperation_index);
    write_u8(out, static_cast<std::uint8_t>(value.trauma_level));
    write_double(out, value.personal_stress);
    write_count(out, value.memories.size());
    for (const NPCMemory& memory : value.memories) write_memory(out, memory);
    write_string(out, value.district_id);
    write_string(out, value.home_id); write_string(out, value.job_id);
    write_u8(out, static_cast<std::uint8_t>(value.current_activity));
    write_count(out, value.schedule.size());
    for (const ScheduleEntry& entry : value.schedule) {
        write_u8(out, static_cast<std::uint8_t>(entry.activity));
        write_u8(out, entry.start_hour); write_u8(out, entry.end_hour);
    }
    write_count(out, value.relationships.size());
    for (const auto& item : value.relationships) {
        write_string(out, item.first); write_double(out, item.second);
    }
    write_count(out, value.goals.size());
    for (const std::string& goal : value.goals) write_string(out, goal);
    write_double(out, value.money); write_double(out, value.hourly_wage);
    write_double(out, value.daily_rent);
    write_double(out, value.work_hours_today);
    write_u8(out, value.commute_disrupted_today ? 1U : 0U);
    write_u32(out, value.missed_work_days);
    write_double(out, value.lost_income);
    write_double(out, value.rent_arrears);
    write_double(out, value.social_need);
    write_double(out, value.isolation);
    write_count(out, value.beliefs.size());
    for (const NPCBelief& belief : value.beliefs) {
        write_string(out, belief.target_entity_id);
        write_u8(out, static_cast<std::uint8_t>(belief.action_tag));
        write_double(out, belief.timestamp_hour);
        write_double(out, belief.confidence);
        write_string(out, belief.source_entity_id);
        write_u8(out, belief.directly_observed ? 1U : 0U);
        write_u32(out, belief.corroborations);
        write_u32(out, belief.contradictions);
    }
    write_double(out, value.loyalty_bias);
    write_double(out, value.skepticism);
    write_double(out, value.compassion);
    write_double(out, value.fairness_value);
    write_double(out, value.safety_value);
    write_double(out, value.freedom_value);
    write_double(out, value.self_interest_value);
    write_count(out, value.belief_revision_history.size());
    for (const BeliefRevision& revision : value.belief_revision_history) {
        write_string(out, revision.target_entity_id);
        write_u8(out, static_cast<std::uint8_t>(revision.action_tag));
        write_double(out, revision.event_timestamp_hour);
        write_double(out, revision.previous_confidence);
        write_double(out, revision.revised_confidence);
        write_u8(out, static_cast<std::uint8_t>(revision.reason));
        write_string(out, revision.source_entity_id);
        write_double(out, revision.recorded_hour);
        write_double(out, revision.source_reliability);
        write_double(out, revision.loyalty_factor);
        write_double(out, revision.compassion_factor);
        write_double(out, revision.skepticism_factor);
        write_double(out, revision.evidence_factor);
        write_count(out, revision.evidence_claim_ids.size());
        for (const auto& id : revision.evidence_claim_ids) write_string(out, id);
        write_count(out, revision.evidence_root_ids.size());
        for (const auto& id : revision.evidence_root_ids) write_string(out, id);
    }
    write_count(out, value.decision_history.size());
    for (const NPCDecisionRecord& record : value.decision_history) {
        write_double(out, record.recorded_hour);
        write_string(out, record.scenario_id);
        write_string(out, record.selected_option_id);
        write_double(out, record.selected_score);
        write_count(out, record.option_scores.size());
        for (const auto& item : record.option_scores) { write_string(out, item.first); write_double(out, item.second); }
        write_count(out, record.relationship_snapshot.size());
        for (const auto& item : record.relationship_snapshot) { write_string(out, item.first); write_double(out, item.second); }
        write_count(out, record.evidence_claim_ids.size());
        for (const auto& id : record.evidence_claim_ids) write_string(out, id);
        write_count(out, record.evidence_root_ids.size());
        for (const auto& id : record.evidence_root_ids) write_string(out, id);
        write_double(out, record.loyalty_bias); write_double(out, record.skepticism);
        write_double(out, record.compassion); write_double(out, record.fairness_value);
        write_double(out, record.safety_value); write_double(out, record.freedom_value);
        write_double(out, record.self_interest_value);
    }
}

NPC read_npc(std::istream& in, std::uint32_t version) {
    NPC value;
    value.entity_id = read_string(in);
    value.age_band = read_enum<AgeBand>(in, 2U, "age band");
    value.moral_shackle = read_double(in);
    value.desperation_index = read_double(in);
    value.trauma_level = read_enum<TraumaLevel>(in, 3U, "trauma level");
    value.personal_stress = read_double(in);
    const std::uint32_t memories = read_count(in);
    value.memories.reserve(memories);
    for (std::uint32_t i = 0; i < memories; ++i) value.memories.push_back(read_memory(in, version));
    value.district_id = read_string(in);
    value.home_id = read_string(in); value.job_id = read_string(in);
    value.current_activity = read_enum<DailyActivity>(in, 7U, "daily activity");
    const std::uint32_t schedules = read_count(in);
    for (std::uint32_t i = 0; i < schedules; ++i) {
        ScheduleEntry entry;
        entry.activity = read_enum<DailyActivity>(in, 7U, "scheduled activity");
        entry.start_hour = read_u8(in); entry.end_hour = read_u8(in);
        if (entry.start_hour > 23U || entry.end_hour > 23U) throw std::runtime_error("invalid schedule hour");
        value.schedule.push_back(entry);
    }
    const std::uint32_t relationships = read_count(in);
    for (std::uint32_t i = 0; i < relationships; ++i) {
        auto id = read_string(in); auto strength = read_double(in);
        if (!value.relationships.emplace(id, strength).second) throw std::runtime_error("duplicate relationship");
    }
    const std::uint32_t goals = read_count(in);
    for (std::uint32_t i = 0; i < goals; ++i) value.goals.push_back(read_string(in));
    value.money = read_double(in); value.hourly_wage = read_double(in); value.daily_rent = read_double(in);
    value.work_hours_today = read_double(in);
    const std::uint8_t commute_disrupted = read_u8(in);
    if (commute_disrupted > 1U) throw std::runtime_error("invalid commute-disrupted flag");
    value.commute_disrupted_today = commute_disrupted != 0U;
    value.missed_work_days = read_u32(in); value.lost_income = read_double(in);
    value.rent_arrears = read_double(in); value.social_need = read_double(in);
    value.isolation = read_double(in);
    if (version >= 8U) {
        const std::uint32_t beliefs = read_count(in);
        value.beliefs.reserve(beliefs);
        for (std::uint32_t i = 0; i < beliefs; ++i) {
            NPCBelief belief;
            belief.target_entity_id = read_string(in);
            belief.action_tag = read_enum<ActionTag>(in, 8U, "belief action");
            belief.timestamp_hour = read_double(in);
            belief.confidence = read_double(in);
            if (belief.confidence < 0.0 || belief.confidence > 1.0)
                throw std::runtime_error("invalid belief confidence");
            belief.source_entity_id = read_string(in);
            const std::uint8_t direct = read_u8(in);
            if (direct > 1U) throw std::runtime_error("invalid direct-observation flag");
            belief.directly_observed = direct != 0U;
            belief.corroborations = read_u32(in);
            belief.contradictions = read_u32(in);
            value.beliefs.push_back(std::move(belief));
        }
    }
    if (version >= 9U) {
        value.loyalty_bias = read_double(in);
        value.skepticism = read_double(in);
        value.compassion = read_double(in);
        if (value.loyalty_bias < 0.0 || value.loyalty_bias > 1.0
            || value.skepticism < 0.0 || value.skepticism > 1.0
            || value.compassion < 0.0 || value.compassion > 1.0) {
            throw std::runtime_error("invalid NPC personality trait");
        }
    }
    if (version >= 10U) {
        value.fairness_value = read_double(in);
        value.safety_value = read_double(in);
        value.freedom_value = read_double(in);
        value.self_interest_value = read_double(in);
        if (value.fairness_value < 0.0 || value.fairness_value > 1.0
            || value.safety_value < 0.0 || value.safety_value > 1.0
            || value.freedom_value < 0.0 || value.freedom_value > 1.0
            || value.self_interest_value < 0.0 || value.self_interest_value > 1.0) {
            throw std::runtime_error("invalid NPC moral value");
        }
    }
    if (version >= 12U) {
        const std::uint32_t revisions = read_count(in);
        for (std::uint32_t i=0; i<revisions; ++i) {
            BeliefRevision item;
            item.target_entity_id=read_string(in);
            item.action_tag=read_enum<ActionTag>(in, 8U, "revision action");
            item.event_timestamp_hour=read_double(in);
            item.previous_confidence=read_double(in);
            item.revised_confidence=read_double(in);
            item.reason=read_enum<BeliefRevisionReason>(in, 2U, "revision reason");
            item.source_entity_id=read_string(in);
            item.recorded_hour=read_double(in);
            item.source_reliability=read_double(in);
            item.loyalty_factor=read_double(in);
            item.compassion_factor=read_double(in);
            item.skepticism_factor=read_double(in);
            item.evidence_factor=read_double(in);
            if (item.target_entity_id.empty() || item.event_timestamp_hour < 0.0
                || item.recorded_hour < 0.0 || item.previous_confidence < 0.0
                || item.previous_confidence > 1.0 || item.revised_confidence < 0.0
                || item.revised_confidence > 1.0 || item.source_reliability < 0.0
                || item.source_reliability > 1.0)
                throw std::runtime_error("invalid belief revision checkpoint");
            for (double factor : {item.loyalty_factor,item.compassion_factor,item.skepticism_factor,item.evidence_factor})
                if (factor < 0.0 || factor > 1.5) throw std::runtime_error("invalid belief revision factor");
            for (std::uint32_t j=0,n=read_count(in); j<n; ++j) item.evidence_claim_ids.push_back(read_string(in));
            for (std::uint32_t j=0,n=read_count(in); j<n; ++j) item.evidence_root_ids.push_back(read_string(in));
            value.belief_revision_history.push_back(std::move(item));
        }
        const std::uint32_t records=read_count(in);
        for (std::uint32_t i=0; i<records; ++i) {
            NPCDecisionRecord item;
            item.recorded_hour=read_double(in); item.scenario_id=read_string(in);
            item.selected_option_id=read_string(in); item.selected_score=read_double(in);
            if (item.recorded_hour < 0.0 || item.scenario_id.empty() || item.selected_option_id.empty())
                throw std::runtime_error("invalid NPC decision record identity");
            for (std::uint32_t j=0,n=read_count(in); j<n; ++j) {
                const auto id=read_string(in); const auto score=read_double(in);
                if (id.empty() || !item.option_scores.emplace(id,score).second)
                    throw std::runtime_error("invalid duplicate decision option score");
            }
            for (std::uint32_t j=0,n=read_count(in); j<n; ++j) {
                const auto id=read_string(in); const auto strength=read_double(in);
                if (id.empty() || !item.relationship_snapshot.emplace(id,strength).second)
                    throw std::runtime_error("invalid duplicate decision relationship");
            }
            for (std::uint32_t j=0,n=read_count(in); j<n; ++j) item.evidence_claim_ids.push_back(read_string(in));
            for (std::uint32_t j=0,n=read_count(in); j<n; ++j) item.evidence_root_ids.push_back(read_string(in));
            item.loyalty_bias=read_double(in); item.skepticism=read_double(in);
            item.compassion=read_double(in); item.fairness_value=read_double(in);
            item.safety_value=read_double(in); item.freedom_value=read_double(in);
            item.self_interest_value=read_double(in);
            for (double trait : {item.loyalty_bias,item.skepticism,item.compassion,item.fairness_value,item.safety_value,item.freedom_value,item.self_interest_value})
                if (trait < 0.0 || trait > 1.0) throw std::runtime_error("invalid decision trait snapshot");
            value.decision_history.push_back(std::move(item));
        }
    }
    return value;
}

void write_district(std::ostream& out, const District& value) {
    write_string(out, value.district_id);
    write_double(out, value.overpopulation);
    write_double(out, value.supply_shortage);
    write_double(out, value.weather_severity);
    write_double(out, value.local_corruption);
    write_double(out, value.security_presence);
    write_u32(out, value.population);
    write_u32(out, value.capacity);
    write_u32(out, value.days_above_critical);
    write_u32(out, value.days_recovering);
    write_u8(out, value.scar_active ? 1U : 0U);
    write_double(out, value.scar_intensity);
    write_double(out, value.shop_stock); write_double(out, value.employment_rate);
    write_double(out, value.housing_availability); write_double(out, value.transport_reliability);
    write_double(out, value.service_capacity); write_double(out, value.cash_circulation);
}

District read_district(std::istream& in) {
    District value;
    value.district_id = read_string(in);
    value.overpopulation = read_double(in);
    value.supply_shortage = read_double(in);
    value.weather_severity = read_double(in);
    value.local_corruption = read_double(in);
    value.security_presence = read_double(in);
    value.population = read_u32(in);
    value.capacity = read_u32(in);
    value.days_above_critical = read_u32(in);
    value.days_recovering = read_u32(in);
    const std::uint8_t scar_active = read_u8(in);
    if (scar_active > 1U) throw std::runtime_error("invalid scar-active flag");
    value.scar_active = scar_active != 0U;
    value.scar_intensity = read_double(in);
    value.shop_stock = read_double(in); value.employment_rate = read_double(in);
    value.housing_availability = read_double(in); value.transport_reliability = read_double(in);
    value.service_capacity = read_double(in); value.cash_circulation = read_double(in);
    return value;
}

void write_world_state(std::ostream& out, const WorldState& value) {
    write_count(out, value.npcs.size());
    for (const NPC& npc : value.npcs) write_npc(out, npc);
    write_count(out, value.districts.size());
    for (const District& district : value.districts) write_district(out, district);
    write_count(out, value.ongoing_events.size());
    for (const OngoingEvent& event : value.ongoing_events) {
        write_string(out, event.event_id); write_string(out, event.district_id);
        write_string(out, event.actor_id);
        write_u8(out, static_cast<std::uint8_t>(event.action_tag));
        write_double(out, event.created_hour); write_double(out, event.severity);
        write_count(out, event.witness_ids.size());
        for (const EntityId& witness : event.witness_ids) write_string(out, witness);
        write_double(out, event.investigation_progress);
        write_u8(out, event.resolved ? 1U : 0U);
    }
    write_count(out, value.businesses.size());
    for (const Business& business : value.businesses) {
        write_string(out, business.business_id);
        write_string(out, business.district_id);
        write_double(out, business.stock);
        write_double(out, business.stock_capacity);
        write_double(out, business.cash);
        write_double(out, business.restock_cost_per_unit);
        write_double(out, business.hourly_wage);
        write_u32(out, business.job_slots);
        write_u8(out, business.open ? 1U : 0U);
    }
    write_count(out, value.housing_units.size());
    for (const HousingUnit& unit : value.housing_units) {
        write_string(out, unit.unit_id); write_string(out, unit.district_id);
        write_u32(out, unit.capacity); write_double(out, unit.daily_rent);
        write_double(out, unit.condition);
    }
}

WorldState read_world_state(std::istream& in, std::uint32_t version) {
    WorldState value;
    const std::uint32_t npcs = read_count(in);
    value.npcs.reserve(npcs);
    for (std::uint32_t i = 0; i < npcs; ++i) value.npcs.push_back(read_npc(in, version));
    const std::uint32_t districts = read_count(in);
    value.districts.reserve(districts);
    for (std::uint32_t i = 0; i < districts; ++i) {
        value.districts.push_back(read_district(in));
    }
    const std::uint32_t events = read_count(in);
    value.ongoing_events.reserve(events);
    for (std::uint32_t i = 0; i < events; ++i) {
        OngoingEvent event;
        event.event_id = read_string(in); event.district_id = read_string(in);
        event.actor_id = read_string(in);
        event.action_tag = read_enum<ActionTag>(in, 8U, "event action");
        event.created_hour = read_double(in); event.severity = read_double(in);
        const std::uint32_t witnesses = read_count(in);
        for (std::uint32_t j = 0; j < witnesses; ++j) event.witness_ids.push_back(read_string(in));
        event.investigation_progress = read_double(in);
        const std::uint8_t resolved = read_u8(in);
        if (resolved > 1U) throw std::runtime_error("invalid event resolution flag");
        event.resolved = resolved != 0U;
        value.ongoing_events.push_back(std::move(event));
    }
    const std::uint32_t businesses = read_count(in);
    value.businesses.reserve(businesses);
    for (std::uint32_t i = 0; i < businesses; ++i) {
        Business business;
        business.business_id = read_string(in);
        business.district_id = read_string(in);
        business.stock = read_double(in);
        business.stock_capacity = read_double(in);
        business.cash = read_double(in);
        business.restock_cost_per_unit = read_double(in);
        business.hourly_wage = read_double(in);
        business.job_slots = read_u32(in);
        const std::uint8_t open = read_u8(in);
        if (open > 1U) throw std::runtime_error("invalid business-open flag");
        business.open = open != 0U;
        value.businesses.push_back(std::move(business));
    }
    const std::uint32_t housing_units = read_count(in);
    value.housing_units.reserve(housing_units);
    for (std::uint32_t i = 0; i < housing_units; ++i) {
        HousingUnit unit;
        unit.unit_id = read_string(in); unit.district_id = read_string(in);
        unit.capacity = read_u32(in); unit.daily_rent = read_double(in);
        unit.condition = read_double(in);
        value.housing_units.push_back(std::move(unit));
    }
    return value;
}

void write_network(std::ostream& out, const FixerNetwork& value) {
    write_string(out, value.district_id);
    write_count(out, value.members.size());
    for (const FixerProfile& member : value.members) {
        write_string(out, member.entity_id);
        write_string(out, member.district_id);
        write_double(out, member.standing);
        write_double(out, member.warrants);
        write_double(out, member.bribes_accepted);
        write_count(out, member.dealings.size());
        for (const std::string& dealing : member.dealings) write_string(out, dealing);
    }
}

FixerNetwork read_network(std::istream& in) {
    FixerNetwork value;
    value.district_id = read_string(in);
    const std::uint32_t members = read_count(in);
    value.members.reserve(members);
    for (std::uint32_t i = 0; i < members; ++i) {
        FixerProfile member;
        member.entity_id = read_string(in);
        member.district_id = read_string(in);
        member.standing = read_double(in);
        member.warrants = read_double(in);
        member.bribes_accepted = read_double(in);
        const std::uint32_t dealings = read_count(in);
        member.dealings.reserve(dealings);
        for (std::uint32_t j = 0; j < dealings; ++j) {
            member.dealings.push_back(read_string(in));
        }
        value.members.push_back(std::move(member));
    }
    return value;
}


void write_life_state(std::ostream& out, const LifeCoordinator& life) {
    write_count(out, life.characters().size());
    for (const auto& [id, character] : life.characters()) {
        write_string(out, id);
        write_u8(out, static_cast<std::uint8_t>(character.status));
        write_u64(out, character.death_day);
        write_string(out, character.death_cause);
        write_count(out, character.conditions.size());
        for (const MedicalCondition& condition : character.conditions) {
            write_string(out, condition.condition_id);
            write_double(out, condition.severity);
            write_double(out, condition.recovery_per_day);
            write_double(out, condition.work_capacity_at_full_severity);
            write_u8(out, condition.lasting_impairment ? 1U : 0U);
            write_double(out, condition.impairment_floor);
            write_double(out, condition.care_hours_per_severity);
        }
        write_count(out, character.treatments.size());
        for (const MedicalTreatment& treatment : character.treatments) {
            write_string(out, treatment.treatment_id);
            write_string(out, treatment.condition_id);
            write_double(out, treatment.effectiveness);
            write_double(out, treatment.daily_cost);
            write_double(out, treatment.complication_risk);
            write_u8(out, treatment.active ? 1U : 0U);
        }
        write_double(out, character.care_need_hours);
        write_double(out, character.lost_income);
        write_u32(out, character.missed_work_days);
        write_count(out, character.personality.size());
        for (const auto& [target, value] : character.personality) {
            write_string(out, target); write_double(out, value);
        }
        write_count(out, character.memories.size());
        for (const auto& [target, value] : character.memories) {
            write_string(out, target); write_double(out, value);
        }
    }
    write_count(out, life.obligations().size());
    for (const LifeObligation& obligation : life.obligations()) {
        write_string(out, obligation.obligation_id);
        write_string(out, obligation.debtor_id);
        write_string(out, obligation.creditor_id);
        write_double(out, obligation.amount_due);
        write_u64(out, obligation.due_day);
        write_u8(out, obligation.settled ? 1U : 0U);
        write_u8(out, obligation.missed ? 1U : 0U);
    }
    write_count(out, life.ghost_windows().size());
    for (const GhostTimeWindow& window : life.ghost_windows()) {
        write_double(out, window.start_hour);
        write_double(out, window.end_hour);
        write_double(out, window.strength);
        write_count(out, window.permitted_actions.size());
        for (const std::string& action : window.permitted_actions) write_string(out, action);
    }
}

void read_life_state(std::istream& in, LifeCoordinator& life, std::uint32_t version) {
    std::map<EntityId, LifeCharacter> characters;
    const std::uint32_t character_count = read_count(in);
    for (std::uint32_t i = 0; i < character_count; ++i) {
        LifeCharacter character;
        character.entity_id = read_string(in);
        character.status = read_enum<LifeStatus>(in, 3U, "life status");
        character.death_day = read_u64(in);
        character.death_cause = read_string(in);
        const std::uint32_t conditions = read_count(in);
        for (std::uint32_t j = 0; j < conditions; ++j) {
            MedicalCondition condition;
            condition.condition_id = read_string(in);
            condition.severity = read_double(in);
            condition.recovery_per_day = read_double(in);
            condition.work_capacity_at_full_severity = read_double(in);
            const std::uint8_t lasting = read_u8(in);
            if (lasting > 1U) throw std::runtime_error("invalid lasting-impairment flag");
            condition.lasting_impairment = lasting != 0U;
            condition.impairment_floor = read_double(in);
            condition.care_hours_per_severity = read_double(in);
            character.conditions.push_back(std::move(condition));
        }
        const std::uint32_t treatments = read_count(in);
        for (std::uint32_t j = 0; j < treatments; ++j) {
            MedicalTreatment treatment;
            treatment.treatment_id = read_string(in);
            treatment.condition_id = read_string(in);
            treatment.effectiveness = read_double(in);
            treatment.daily_cost = read_double(in);
            treatment.complication_risk = read_double(in);
            const std::uint8_t active = read_u8(in);
            if (active > 1U) throw std::runtime_error("invalid treatment-active flag");
            treatment.active = active != 0U;
            character.treatments.push_back(std::move(treatment));
        }
        character.care_need_hours = read_double(in);
        character.lost_income = read_double(in);
        character.missed_work_days = read_u32(in);
        const std::uint32_t personality = read_count(in);
        for (std::uint32_t j = 0; j < personality; ++j) {
            const std::string target = read_string(in);
            if (!character.personality.emplace(target, read_double(in)).second)
                throw std::runtime_error("duplicate life personality entry");
        }
        const std::uint32_t memories = read_count(in);
        for (std::uint32_t j = 0; j < memories; ++j) {
            const std::string target = read_string(in);
            if (!character.memories.emplace(target, read_double(in)).second)
                throw std::runtime_error("duplicate life memory entry");
        }
        const EntityId id = character.entity_id;
        if (id.empty() || !characters.emplace(id, std::move(character)).second)
            throw std::runtime_error("duplicate or empty life character id");
    }
    std::vector<LifeObligation> obligations;
    const std::uint32_t obligation_count = read_count(in);
    obligations.reserve(obligation_count);
    for (std::uint32_t i = 0; i < obligation_count; ++i) {
        LifeObligation obligation;
        obligation.obligation_id = read_string(in);
        obligation.debtor_id = read_string(in);
        obligation.creditor_id = read_string(in);
        obligation.amount_due = read_double(in);
        obligation.due_day = read_u64(in);
        const std::uint8_t settled = read_u8(in);
        const std::uint8_t missed = read_u8(in);
        if (settled > 1U || missed > 1U) throw std::runtime_error("invalid obligation flags");
        obligation.settled = settled != 0U;
        obligation.missed = missed != 0U;
        obligations.push_back(std::move(obligation));
    }
    std::vector<GhostTimeWindow> windows;
    const std::uint32_t window_count = read_count(in);
    windows.reserve(window_count);
    for (std::uint32_t i = 0; i < window_count; ++i) {
        GhostTimeWindow window{read_double(in), read_double(in), read_double(in)};
        if (version >= 7U) {
            const std::uint32_t action_count = read_count(in);
            window.permitted_actions.clear();
            window.permitted_actions.reserve(action_count);
            for (std::uint32_t j = 0; j < action_count; ++j)
                window.permitted_actions.push_back(read_string(in));
        }
        windows.push_back(std::move(window));
    }
    life.restore_snapshot(std::move(characters), std::move(obligations), std::move(windows));
}


void write_information_claim(std::ostream& out, const InformationClaim& claim) {
    write_string(out, claim.claim_id); write_string(out, claim.subject_key);
    write_string(out, claim.proposition_key); write_string(out, claim.root_evidence_id);
    write_string(out, claim.parent_claim_id); write_string(out, claim.source_entity_id);
    write_string(out, claim.recipient_entity_id);
    if (claim.created_tick < 0) throw std::invalid_argument("negative information claim tick");
    write_u64(out, static_cast<std::uint64_t>(claim.created_tick));
    write_double(out, claim.confidence); write_u32(out, claim.hop_count);
    write_u8(out, static_cast<std::uint8_t>(claim.kind));
}

InformationClaim read_information_claim(std::istream& in) {
    InformationClaim claim;
    claim.claim_id=read_string(in); claim.subject_key=read_string(in);
    claim.proposition_key=read_string(in); claim.root_evidence_id=read_string(in);
    claim.parent_claim_id=read_string(in); claim.source_entity_id=read_string(in);
    claim.recipient_entity_id=read_string(in);
    const auto tick=read_u64(in);
    if (tick > static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max()))
        throw std::runtime_error("information claim tick out of range");
    claim.created_tick=static_cast<std::int64_t>(tick);
    claim.confidence=read_double(in); claim.hop_count=read_u32(in);
    claim.kind=read_enum<InformationKind>(in,3U,"information kind");
    return claim;
}

void write_information_ledger(std::ostream& out, const InformationLedger& ledger) {
    std::vector<InformationClaim> claims;
    claims.reserve(ledger.size());
    for (const auto& [id, claim] : ledger.claims()) { (void)id; claims.push_back(claim); }
    std::sort(claims.begin(), claims.end(), [](const auto& a, const auto& b) {
        if (a.hop_count != b.hop_count) return a.hop_count < b.hop_count;
        return a.claim_id < b.claim_id;
    });
    write_count(out, claims.size());
    for (const auto& claim : claims) write_information_claim(out, claim);
}

void read_information_ledger(std::istream& in, InformationLedger& ledger) {
    const auto count=read_count(in);
    for (std::uint32_t i=0; i<count; ++i) {
        const auto claim=read_information_claim(in);
        const auto result=ledger.record(claim);
        if (!result.accepted)
            throw std::runtime_error("invalid information ledger snapshot: "+result.error);
    }
}


void validate_investigation_journal_projection(
    const InvestigationCase& item, const OngoingEvent& event) {
    const auto fail = []() {
        throw std::invalid_argument("investigation journal does not reproduce its case projection");
    };
    if (item.journal.empty()) fail();

    std::set<std::string> allowed_roots;
    for (const auto& witness : event.witness_ids)
        allowed_roots.insert(item.case_id + ":" + witness);

    const InvestigationJournalEntry& opened = item.journal.front();
    if (opened.sequence != 0U || opened.kind != InvestigationJournalKind::Opened
        || opened.tick != item.opened_tick
        || opened.entry_id != "case:" + item.case_id + ":opened"
        || !opened.actor_id.empty() || !opened.subject_id.empty()
        || !opened.evidence_root_id.empty() || !opened.reason.empty()
        || opened.confidence != 0.0) fail();

    std::string investigator_id;
    std::string suspect_id;
    std::set<std::string> collected_roots;
    std::int64_t closed_tick = -1;
    std::string closure_reason;
    bool closed = false;

    for (std::size_t index = 1; index < item.journal.size(); ++index) {
        const auto& entry = item.journal[index];
        if (closed) fail();
        switch (entry.kind) {
            case InvestigationJournalKind::Opened:
                fail();
                break;
            case InvestigationJournalKind::Assigned:
                if (!has_non_whitespace(entry.actor_id) || !has_non_whitespace(entry.subject_id)
                    || entry.entry_id != "case:" + item.case_id + ":assign:"
                        + std::to_string(entry.tick) + ":" + entry.subject_id
                    || (!investigator_id.empty() && entry.actor_id != investigator_id)
                    || (investigator_id.empty() && entry.actor_id != entry.subject_id)) fail();
                investigator_id = entry.subject_id;
                break;
            case InvestigationJournalKind::EvidenceCollected: {
                if (!has_non_whitespace(investigator_id) || entry.actor_id != investigator_id
                    || !allowed_roots.contains(entry.evidence_root_id)
                    || !collected_roots.insert(entry.evidence_root_id).second
                    || entry.entry_id != "case:" + item.case_id + ":evidence:" + entry.evidence_root_id) fail();
                const auto evidence = std::find_if(
                    item.evidence.begin(), item.evidence.end(),
                    [&entry](const InvestigationEvidence& candidate) {
                        return candidate.root_evidence_id == entry.evidence_root_id;
                    });
                if (evidence == item.evidence.end()
                    || evidence->source_holder_id != entry.subject_id
                    || evidence->collected_by_id != entry.actor_id
                    || evidence->collected_tick != entry.tick
                    || evidence->confidence != entry.confidence) fail();
                break;
            }
            case InvestigationJournalKind::SuspectIdentified:
                if (!has_non_whitespace(investigator_id) || entry.actor_id != investigator_id
                    || entry.subject_id != event.actor_id || collected_roots.empty()
                    || entry.entry_id != "case:" + item.case_id + ":suspect:"
                        + std::to_string(entry.tick) + ":" + entry.subject_id) fail();
                suspect_id = entry.subject_id;
                break;
            case InvestigationJournalKind::Closed:
                if (!has_non_whitespace(investigator_id) || entry.actor_id != investigator_id
                    || !has_non_whitespace(entry.reason)
                    || entry.entry_id != "case:" + item.case_id + ":closed:"
                        + std::to_string(entry.tick)) fail();
                closed = true;
                closed_tick = entry.tick;
                closure_reason = entry.reason;
                break;
        }
    }

    if (collected_roots.size() != item.evidence.size()
        || investigator_id != item.investigator_id
        || suspect_id != item.suspect_id
        || (closed ? item.status != InvestigationCaseStatus::Closed
                   : item.status != InvestigationCaseStatus::Open)
        || (closed ? item.closed_tick != closed_tick || item.closure_reason != closure_reason
                   : item.closed_tick != -1 || !item.closure_reason.empty())) fail();
}

void write_investigation_cases(std::ostream& out, const WorldState& state) {
    write_count(out, state.investigation_cases.size());
    for (const auto& item : state.investigation_cases) {
        if (item.case_id.empty() || item.actor_id.empty() || item.opened_tick < 0
            || (item.status == InvestigationCaseStatus::Open
                && (item.closed_tick != -1 || !item.closure_reason.empty()))
            || (item.status == InvestigationCaseStatus::Closed
                && (item.closed_tick < item.opened_tick || item.closure_reason.empty()))) {
            throw std::invalid_argument("invalid investigation case identity or lifecycle");
        }
        const auto source_event = std::find_if(state.ongoing_events.begin(), state.ongoing_events.end(),
            [&item](const OngoingEvent& candidate) { return candidate.event_id == item.case_id; });
        if (source_event == state.ongoing_events.end() || source_event->actor_id != item.actor_id
            || (source_event->action_tag != ActionTag::CrimeTheft
                && source_event->action_tag != ActionTag::CrimeAssault
                && source_event->action_tag != ActionTag::CrimeArmedAssault
                && source_event->action_tag != ActionTag::CrimeVandalism)) {
            throw std::invalid_argument("investigation case must reference its authoritative criminal event");
        }
        validate_investigation_journal_projection(item, *source_event);
        std::set<std::string> original_roots;
        for (const auto& witness : source_event->witness_ids)
            original_roots.insert(item.case_id + ":" + witness);
        write_string(out, item.case_id);
        write_string(out, item.actor_id);
        write_string(out, item.investigator_id);
        write_string(out, item.suspect_id);
        write_u8(out, static_cast<std::uint8_t>(item.status));
        write_u64(out, static_cast<std::uint64_t>(item.opened_tick));
        write_u64(out, std::bit_cast<std::uint64_t>(item.closed_tick));
        write_string(out, item.closure_reason);
        write_count(out, item.evidence.size());
        std::set<std::string> roots;
        for (const auto& evidence : item.evidence) {
            if (evidence.root_evidence_id.empty() || evidence.source_holder_id.empty()
                || evidence.collected_by_id.empty() || evidence.collected_tick < item.opened_tick
                || !std::isfinite(evidence.confidence) || evidence.confidence < 0.0
                || evidence.confidence > 1.0 || !roots.insert(evidence.root_evidence_id).second
                || !original_roots.contains(evidence.root_evidence_id)) {
                throw std::invalid_argument("invalid or duplicate collected investigation evidence");
            }
            write_string(out, evidence.root_evidence_id);
            write_string(out, evidence.source_holder_id);
            write_string(out, evidence.collected_by_id);
            write_u64(out, static_cast<std::uint64_t>(evidence.collected_tick));
            write_double(out, evidence.confidence);
        }
        write_count(out, item.journal.size());
        std::int64_t previous_tick = -1;
        std::set<std::string> entry_ids;
        for (std::size_t index = 0; index < item.journal.size(); ++index) {
            const auto& entry = item.journal[index];
            const bool confidence_valid = std::isfinite(entry.confidence)
                && entry.confidence >= 0.0 && entry.confidence <= 1.0;
            bool payload_valid = false;
            switch (entry.kind) {
                case InvestigationJournalKind::Opened:
                    payload_valid = entry.actor_id.empty() && entry.subject_id.empty()
                        && entry.evidence_root_id.empty() && entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
                case InvestigationJournalKind::Assigned:
                    payload_valid = has_non_whitespace(entry.actor_id) && has_non_whitespace(entry.subject_id)
                        && entry.evidence_root_id.empty() && entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
                case InvestigationJournalKind::EvidenceCollected:
                    payload_valid = has_non_whitespace(entry.actor_id) && has_non_whitespace(entry.subject_id)
                        && has_non_whitespace(entry.evidence_root_id) && entry.reason.empty()
                        && confidence_valid;
                    break;
                case InvestigationJournalKind::SuspectIdentified:
                    payload_valid = has_non_whitespace(entry.actor_id) && has_non_whitespace(entry.subject_id)
                        && entry.evidence_root_id.empty() && entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
                case InvestigationJournalKind::Closed:
                    payload_valid = has_non_whitespace(entry.actor_id) && entry.subject_id.empty()
                        && entry.evidence_root_id.empty() && !entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
            }
            if (entry.sequence != index || entry.tick < item.opened_tick
                || entry.tick < previous_tick || entry.entry_id.empty()
                || !entry_ids.insert(entry.entry_id).second || !confidence_valid || !payload_valid) {
                throw std::invalid_argument("invalid investigation journal ordering or transition payload");
            }
            previous_tick = entry.tick;
            write_u64(out, entry.sequence);
            write_u8(out, static_cast<std::uint8_t>(entry.kind));
            write_u64(out, static_cast<std::uint64_t>(entry.tick));
            write_string(out, entry.actor_id);
            write_string(out, entry.subject_id);
            write_string(out, entry.evidence_root_id);
            write_string(out, entry.reason);
            write_string(out, entry.entry_id);
            write_double(out, entry.confidence);
        }
        for (const auto& evidence : item.evidence) {
            const auto journal_entry = std::find_if(
                item.journal.begin(), item.journal.end(),
                [&evidence](const InvestigationJournalEntry& entry) {
                    return entry.kind == InvestigationJournalKind::EvidenceCollected
                        && entry.evidence_root_id == evidence.root_evidence_id;
                });
            if (journal_entry == item.journal.end()
                || journal_entry->actor_id != evidence.collected_by_id
                || journal_entry->subject_id != evidence.source_holder_id
                || journal_entry->tick != evidence.collected_tick
                || journal_entry->confidence != evidence.confidence) {
                throw std::invalid_argument("investigation evidence and journal provenance disagree");
            }
        }
    }
}

void read_investigation_cases(std::istream& in, WorldState& state, std::uint32_t version) {
    const auto count = read_count(in);
    std::set<std::string> case_ids;
    state.investigation_cases.reserve(count);
    for (std::uint32_t i = 0; i < count; ++i) {
        InvestigationCase item;
        item.case_id = read_string(in);
        item.actor_id = read_string(in);
        item.investigator_id = read_string(in);
        item.suspect_id = read_string(in);
        item.status = read_enum<InvestigationCaseStatus>(in, 1U, "investigation case status");
        const auto opened = read_u64(in);
        if (opened > static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max()))
            throw std::runtime_error("investigation opened tick out of range");
        item.opened_tick = static_cast<std::int64_t>(opened);
        item.closed_tick = std::bit_cast<std::int64_t>(read_u64(in));
        item.closure_reason = read_string(in);
        if (item.case_id.empty() || item.actor_id.empty() || !case_ids.insert(item.case_id).second
            || (item.status == InvestigationCaseStatus::Open
                && (item.closed_tick != -1 || !item.closure_reason.empty()))
            || (item.status == InvestigationCaseStatus::Closed
                && (item.closed_tick < item.opened_tick || item.closure_reason.empty()))) {
            throw std::runtime_error("invalid investigation case identity or lifecycle");
        }
        const auto evidence_count = read_count(in);
        std::set<std::string> roots;
        for (std::uint32_t j = 0; j < evidence_count; ++j) {
            InvestigationEvidence evidence;
            evidence.root_evidence_id = read_string(in);
            evidence.source_holder_id = read_string(in);
            evidence.collected_by_id = read_string(in);
            const auto tick = read_u64(in);
            if (tick > static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max()))
                throw std::runtime_error("investigation evidence tick out of range");
            evidence.collected_tick = static_cast<std::int64_t>(tick);
            evidence.confidence = read_double(in);
            if (evidence.root_evidence_id.empty() || evidence.source_holder_id.empty()
                || evidence.collected_by_id.empty() || evidence.collected_tick < item.opened_tick
                || evidence.confidence < 0.0 || evidence.confidence > 1.0
                || !roots.insert(evidence.root_evidence_id).second)
                throw std::runtime_error("invalid or duplicate collected investigation evidence");
            item.evidence.push_back(std::move(evidence));
        }
        const auto journal_count = read_count(in);
        std::int64_t previous_tick = -1;
        std::set<std::string> entry_ids;
        for (std::uint32_t j = 0; j < journal_count; ++j) {
            InvestigationJournalEntry entry;
            entry.sequence = read_u64(in);
            entry.kind = read_enum<InvestigationJournalKind>(in, 4U, "investigation journal kind");
            const auto tick = read_u64(in);
            if (tick > static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max()))
                throw std::runtime_error("investigation journal tick out of range");
            entry.tick = static_cast<std::int64_t>(tick);
            entry.actor_id = read_string(in);
            entry.subject_id = read_string(in);
            entry.evidence_root_id = read_string(in);
            entry.reason = read_string(in);
            if (version >= 14U) {
                entry.entry_id = read_string(in);
                entry.confidence = read_double(in);
            } else {
                switch (entry.kind) {
                    case InvestigationJournalKind::Opened:
                        entry.entry_id = "case:" + item.case_id + ":opened";
                        if (entry.actor_id == "system") entry.actor_id.clear();
                        break;
                    case InvestigationJournalKind::Assigned:
                        entry.entry_id = "case:" + item.case_id + ":assign:"
                            + std::to_string(entry.tick) + ":" + entry.subject_id;
                        break;
                    case InvestigationJournalKind::EvidenceCollected:
                        entry.entry_id = "case:" + item.case_id + ":evidence:" + entry.evidence_root_id;
                        for (const auto& evidence : item.evidence)
                            if (evidence.root_evidence_id == entry.evidence_root_id)
                                entry.confidence = evidence.confidence;
                        break;
                    case InvestigationJournalKind::SuspectIdentified:
                        entry.entry_id = "case:" + item.case_id + ":suspect:"
                            + std::to_string(entry.tick) + ":" + entry.subject_id;
                        break;
                    case InvestigationJournalKind::Closed:
                        entry.entry_id = "case:" + item.case_id + ":closed:" + std::to_string(entry.tick);
                        break;
                }
            }
            const bool confidence_valid = std::isfinite(entry.confidence)
                && entry.confidence >= 0.0 && entry.confidence <= 1.0;
            bool payload_valid = false;
            switch (entry.kind) {
                case InvestigationJournalKind::Opened:
                    payload_valid = entry.actor_id.empty() && entry.subject_id.empty()
                        && entry.evidence_root_id.empty() && entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
                case InvestigationJournalKind::Assigned:
                    payload_valid = !entry.actor_id.empty() && !entry.subject_id.empty()
                        && entry.evidence_root_id.empty() && entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
                case InvestigationJournalKind::EvidenceCollected:
                    payload_valid = !entry.actor_id.empty() && !entry.subject_id.empty()
                        && !entry.evidence_root_id.empty() && entry.reason.empty()
                        && confidence_valid;
                    break;
                case InvestigationJournalKind::SuspectIdentified:
                    payload_valid = !entry.actor_id.empty() && !entry.subject_id.empty()
                        && entry.evidence_root_id.empty() && entry.reason.empty()
                        && entry.confidence == 0.0;
                    break;
                case InvestigationJournalKind::Closed:
                    payload_valid = has_non_whitespace(entry.actor_id) && entry.subject_id.empty()
                        && entry.evidence_root_id.empty() && has_non_whitespace(entry.reason)
                        && entry.confidence == 0.0;
                    break;
            }
            if (entry.sequence != j || entry.tick < item.opened_tick
                || entry.tick < previous_tick || entry.entry_id.empty()
                || !entry_ids.insert(entry.entry_id).second || !confidence_valid || !payload_valid)
                throw std::runtime_error("invalid investigation journal ordering or transition payload");
            previous_tick = entry.tick;
            item.journal.push_back(std::move(entry));
        }
        for (const auto& evidence : item.evidence) {
            const auto journal_entry = std::find_if(
                item.journal.begin(), item.journal.end(),
                [&evidence](const InvestigationJournalEntry& entry) {
                    return entry.kind == InvestigationJournalKind::EvidenceCollected
                        && entry.evidence_root_id == evidence.root_evidence_id;
                });
            if (journal_entry == item.journal.end()
                || journal_entry->actor_id != evidence.collected_by_id
                || journal_entry->subject_id != evidence.source_holder_id
                || journal_entry->tick != evidence.collected_tick
                || journal_entry->confidence != evidence.confidence) {
                throw std::runtime_error("investigation evidence and journal provenance disagree");
            }
        }
        const auto event = std::find_if(state.ongoing_events.begin(), state.ongoing_events.end(),
            [&item](const OngoingEvent& candidate) { return candidate.event_id == item.case_id; });
        if (event == state.ongoing_events.end() || event->actor_id != item.actor_id
            || (event->action_tag != ActionTag::CrimeTheft
                && event->action_tag != ActionTag::CrimeAssault
                && event->action_tag != ActionTag::CrimeArmedAssault
                && event->action_tag != ActionTag::CrimeVandalism))
            throw std::runtime_error("investigation case does not match an authoritative criminal event");
        validate_investigation_journal_projection(item, *event);
        std::set<std::string> original_roots;
        for (const auto& witness : event->witness_ids)
            original_roots.insert(item.case_id + ":" + witness);
        for (const auto& evidence : item.evidence)
            if (!original_roots.contains(evidence.root_evidence_id))
                throw std::runtime_error("investigation evidence is not rooted in an original incident witness");
        state.investigation_cases.push_back(std::move(item));
    }
}

} // namespace

void save_world(const SimulationWorld& world, std::ostream& output) {
    output.write(kMagicV14.data(), static_cast<std::streamsize>(kMagicV14.size()));
    if (!output) throw std::runtime_error("failed writing world snapshot header");
    write_u32(output, kWorldSaveVersion);
    write_double(output, world.total_hours());
    write_double(output, world.real_time_seconds());
    write_u64(output, world.random_state());
    write_world_state(output, world.state());
    write_count(output, world.fixer_networks().size());
    for (const FixerNetwork& network : world.fixer_networks()) write_network(output, network);
    write_life_state(output, world.life_system());
    write_information_ledger(output, world.information_ledger());
    write_investigation_cases(output, world.state());
}

SimulationWorld load_world(std::istream& input) {
    std::array<char, kMagicV8.size()> magic{};
    input.read(magic.data(), static_cast<std::streamsize>(magic.size()));
    if (!input) throw std::runtime_error("truncated world snapshot header");
    const bool is_v5 = magic == kMagicV5;
    const bool is_v6 = magic == kMagicV6;
    const bool is_v7 = magic == kMagicV7;
    const bool is_v8 = magic == kMagicV8;
    const bool is_v9 = magic == kMagicV9;
    const bool is_v10 = magic == kMagicV10;
    const bool is_v11 = magic == kMagicV11;
    const bool is_v12 = magic == kMagicV12;
    const bool is_v13 = magic == kMagicV13;
    const bool is_v14 = magic == kMagicV14;
    if (!is_v5 && !is_v6 && !is_v7 && !is_v8 && !is_v9 && !is_v10 && !is_v11 && !is_v12 && !is_v13 && !is_v14) throw std::runtime_error("invalid world snapshot magic");
    const std::uint32_t version = read_u32(input);
    if ((version == 5U && !is_v5) || (version == 6U && !is_v6)
        || (version == 7U && !is_v7) || (version == 8U && !is_v8)
        || (version == 9U && !is_v9) || (version == 10U && !is_v10) || (version == 11U && !is_v11) || (version == 12U && !is_v12) || (version == 13U && !is_v13) || (version == 14U && !is_v14)
        || (version != 5U && version != 6U && version != 7U && version != 8U
            && version != 9U && version != 10U && version != 11U && version != 12U && version != 13U && version != 14U)) {
        throw std::runtime_error("unsupported world snapshot version");
    }

    const double total_hours = read_double(input);
    if (total_hours < 0.0) throw std::runtime_error("snapshot has negative simulation time");
    const double real_time_seconds = version >= 11U ? read_double(input) : 0.0;
    if (real_time_seconds < 0.0) throw std::runtime_error("snapshot has negative real time");
    const std::uint64_t random_state = read_u64(input);
    WorldState state = read_world_state(input, version);
    const std::uint32_t networks = read_count(input);
    std::vector<FixerNetwork> fixer_networks;
    fixer_networks.reserve(networks);
    for (std::uint32_t i = 0; i < networks; ++i) {
        fixer_networks.push_back(read_network(input));
    }

    SimulationWorld world(std::move(state), total_hours, random_state, real_time_seconds);
    world.fixer_networks() = std::move(fixer_networks);
    if (version >= 6U) read_life_state(input, world.life_system(), version);
    if (version >= 12U) read_information_ledger(input, world.information_ledger());
    if (version >= 13U) read_investigation_cases(input, world.state(), version);
    return world;
}

void save_traffic_recovery_checkpoint(
    const TrafficRecoveryCheckpoint& checkpoint, std::ostream& output) {
    // Validate the complete checkpoint before writing any bytes.
    LaneTrafficCoordinator lanes(checkpoint.lanes.lease_ticks);
    lanes.restore(checkpoint.lanes);
    IntersectionTrafficCoordinator intersections(checkpoint.intersections.lease_ticks);
    intersections.restore(checkpoint.intersections);
    JourneyReservationManager journeys;
    journeys.restore(checkpoint.journey_occupancy);
    // A checkpoint that can be written must also be loadable: every declared
    // physical occupancy must have its still-live admission token.
    for (const auto& occupancy : checkpoint.journey_occupancy) {
        const auto lane = std::find_if(checkpoint.lanes.reservations.begin(),
            checkpoint.lanes.reservations.end(), [&occupancy](const LaneReservation& item) {
                return item.entity_id == occupancy.entity_id && item.lane_id == occupancy.lane_id;
            });
        if (lane == checkpoint.lanes.reservations.end())
            throw std::invalid_argument("journey occupancy has no live lane reservation");
        if (!occupancy.intersection_id.empty()) {
            const auto intersection = std::find_if(checkpoint.intersections.reservations.begin(),
                checkpoint.intersections.reservations.end(), [&occupancy](const IntersectionReservation& item) {
                    return item.entity_id == occupancy.entity_id
                        && item.intersection_id == occupancy.intersection_id
                        && item.movement_id == occupancy.movement_id;
                });
            if (intersection == checkpoint.intersections.reservations.end())
                throw std::invalid_argument("journey occupancy has no live intersection reservation");
        }
    }
    RouteProgressMonitor progress(checkpoint.progress_stall_threshold);
    progress.restore(checkpoint.route_progress);
    TrafficDeadlockDetector detector;
    std::vector<WaitForEdge> graph;
    std::set<std::tuple<std::string, std::string, BlockedResourceKind, std::string>> unique_wait_edges;
    std::set<std::pair<std::string, std::string>> unique_graph_edges;
    for (const auto& edge : checkpoint.pending_wait_edges) {
        if (edge.waiter_id.empty() || edge.blocker_id.empty() || edge.waiter_id == edge.blocker_id
            || edge.resource_id.empty()
            || (edge.resource_kind != BlockedResourceKind::Lane
                && edge.resource_kind != BlockedResourceKind::Intersection)
            || !unique_wait_edges.emplace(edge.waiter_id, edge.blocker_id,
                edge.resource_kind, edge.resource_id).second)
            throw std::invalid_argument("invalid or duplicate pending resource wait edge");
        if (unique_graph_edges.emplace(edge.waiter_id, edge.blocker_id).second)
            graph.push_back({edge.waiter_id, edge.blocker_id});
    }
    (void)detector.detect(graph);
    for (const auto& proposal : checkpoint.pending_proposals) {
        if (proposal.participants.empty() || proposal.yielding_entity_id.empty()
            || !std::is_sorted(proposal.participants.begin(), proposal.participants.end())
            || std::adjacent_find(proposal.participants.begin(), proposal.participants.end())
                != proposal.participants.end()
            || std::any_of(proposal.participants.begin(), proposal.participants.end(),
                [](const std::string& participant) { return participant.empty(); })
            || !std::binary_search(proposal.participants.begin(), proposal.participants.end(),
                proposal.yielding_entity_id))
            throw std::invalid_argument("invalid pending deadlock proposal identity");
        for (const auto& resource : proposal.blocking_resources) {
            if (resource.resource_id.empty() || resource.current_owner_id.empty()
                || (resource.kind != BlockedResourceKind::Lane
                    && resource.kind != BlockedResourceKind::Intersection))
                throw std::invalid_argument("invalid pending deadlock resource");
        }
        for (const auto& request : proposal.replacement_lane_requests) {
            if (request.entity_id != proposal.yielding_entity_id || request.lane_id.empty())
                throw std::invalid_argument("invalid pending replacement lane request");
        }
        for (const auto& request : proposal.replacement_intersection_requests) {
            if (request.entity_id != proposal.yielding_entity_id
                || request.intersection_id.empty() || request.movement_id.empty())
                throw std::invalid_argument("invalid pending replacement intersection request");
        }
    }

    // Stage the complete record so validation and encoding failures never
    // leave a partially written checkpoint in the caller's stream.
    std::ostringstream staged_output(std::ios::out | std::ios::binary);
    constexpr std::array<char, 8> magic{{'S','R','E','T','R','A','F','1'}};
    staged_output.write(magic.data(), static_cast<std::streamsize>(magic.size()));
    if (!staged_output) throw std::runtime_error("failed staging traffic checkpoint header");
    write_u32(staged_output, 1U);

    write_u64(staged_output, checkpoint.lanes.lease_ticks);
    write_u64(staged_output, checkpoint.lanes.current_tick);
    write_u8(staged_output, checkpoint.lanes.tick_initialized ? 1U : 0U);
    write_count(staged_output, checkpoint.lanes.capacities.size());
    for (const auto& [lane, capacity] : checkpoint.lanes.capacities) {
        write_string(staged_output, lane); write_u64(staged_output, static_cast<std::uint64_t>(capacity));
    }
    write_count(staged_output, checkpoint.lanes.reservations.size());
    for (const auto& item : checkpoint.lanes.reservations) {
        write_string(staged_output, item.lane_id); write_string(staged_output, item.entity_id);
        write_u64(staged_output, item.expires_at_tick);
        write_u32(staged_output, static_cast<std::uint32_t>(item.priority));
        write_u64(staged_output, item.consecutive_wait_ticks);
    }
    write_count(staged_output, checkpoint.lanes.waiting.size());
    for (const auto& item : checkpoint.lanes.waiting) {
        write_string(staged_output, item.lane_id); write_string(staged_output, item.entity_id);
        write_u64(staged_output, item.wait_ticks);
    }

    write_u64(staged_output, checkpoint.intersections.lease_ticks);
    write_u64(staged_output, checkpoint.intersections.current_tick);
    write_u8(staged_output, checkpoint.intersections.tick_initialized ? 1U : 0U);
    write_count(staged_output, checkpoint.intersections.movements.size());
    for (const auto& item : checkpoint.intersections.movements) {
        write_string(staged_output, item.intersection_id); write_string(staged_output, item.movement_id);
        write_count(staged_output, item.conflict_zone_ids.size());
        for (const auto& zone : item.conflict_zone_ids) write_string(staged_output, zone);
    }
    write_count(staged_output, checkpoint.intersections.reservations.size());
    for (const auto& item : checkpoint.intersections.reservations) {
        write_string(staged_output, item.intersection_id); write_string(staged_output, item.movement_id);
        write_string(staged_output, item.entity_id); write_u64(staged_output, item.expires_at_tick);
        write_u32(staged_output, static_cast<std::uint32_t>(item.priority));
        write_u64(staged_output, item.consecutive_wait_ticks);
    }
    write_count(staged_output, checkpoint.intersections.waiting.size());
    for (const auto& item : checkpoint.intersections.waiting) {
        write_string(staged_output, item.intersection_id); write_string(staged_output, item.entity_id);
        write_u64(staged_output, item.wait_ticks);
    }

    write_count(staged_output, checkpoint.journey_occupancy.size());
    for (const auto& item : checkpoint.journey_occupancy) {
        write_string(staged_output, item.entity_id); write_string(staged_output, item.lane_id);
        write_string(staged_output, item.intersection_id); write_string(staged_output, item.movement_id);
    }
    write_u64(staged_output, checkpoint.progress_stall_threshold);
    write_count(staged_output, checkpoint.route_progress.size());
    for (const auto& item : checkpoint.route_progress) {
        write_string(staged_output, item.entity_id); write_u64(staged_output, item.last_tick);
        write_double(staged_output, item.last_progress); write_u64(staged_output, item.stalled_ticks);
    }
    write_count(staged_output, checkpoint.pending_wait_edges.size());
    for (const auto& item : checkpoint.pending_wait_edges) {
        write_string(staged_output, item.waiter_id); write_string(staged_output, item.blocker_id);
        write_u8(staged_output, static_cast<std::uint8_t>(item.resource_kind));
        write_string(staged_output, item.resource_id);
    }
    write_count(staged_output, checkpoint.pending_proposals.size());
    for (const auto& proposal : checkpoint.pending_proposals) {
        write_count(staged_output, proposal.participants.size());
        for (const auto& participant : proposal.participants) write_string(staged_output, participant);
        write_string(staged_output, proposal.yielding_entity_id);
        write_count(staged_output, proposal.blocking_resources.size());
        for (const auto& resource : proposal.blocking_resources) {
            write_u8(staged_output, static_cast<std::uint8_t>(resource.kind));
            write_string(staged_output, resource.resource_id); write_string(staged_output, resource.current_owner_id);
        }
        write_count(staged_output, proposal.replacement_lane_requests.size());
        for (const auto& request : proposal.replacement_lane_requests) {
            write_string(staged_output, request.lane_id); write_string(staged_output, request.entity_id);
            write_u32(staged_output, static_cast<std::uint32_t>(request.priority));
        }
        write_count(staged_output, proposal.replacement_intersection_requests.size());
        for (const auto& request : proposal.replacement_intersection_requests) {
            write_string(staged_output, request.intersection_id); write_string(staged_output, request.movement_id);
            write_string(staged_output, request.entity_id); write_u32(staged_output, static_cast<std::uint32_t>(request.priority));
        }
    }

    const std::string encoded = staged_output.str();
    output.write(encoded.data(), static_cast<std::streamsize>(encoded.size()));
    if (!output) throw std::runtime_error("failed writing traffic recovery checkpoint");
}

TrafficRecoveryCheckpoint load_traffic_recovery_checkpoint(std::istream& input) {
    constexpr std::array<char, 8> expected{{'S','R','E','T','R','A','F','1'}};
    std::array<char, 8> magic{};
    input.read(magic.data(), static_cast<std::streamsize>(magic.size()));
    if (!input || magic != expected || read_u32(input) != 1U)
        throw std::runtime_error("invalid traffic recovery checkpoint header");
    TrafficRecoveryCheckpoint result;
    const auto read_flag = [&input]() {
        const auto value = read_u8(input);
        if (value > 1U) throw std::runtime_error("invalid traffic checkpoint boolean");
        return value != 0U;
    };
    result.lanes.lease_ticks = read_u64(input);
    result.lanes.current_tick = read_u64(input);
    result.lanes.tick_initialized = read_flag();
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i) {
        const auto lane=read_string(input); const auto capacity=read_u64(input);
        if (capacity > std::numeric_limits<std::size_t>::max()
            || !result.lanes.capacities.emplace(lane, static_cast<std::size_t>(capacity)).second)
            throw std::runtime_error("invalid lane capacity checkpoint");
    }
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i) {
        LaneReservation item;
        item.lane_id=read_string(input); item.entity_id=read_string(input);
        item.expires_at_tick=read_u64(input); item.priority=static_cast<std::int32_t>(read_u32(input));
        item.consecutive_wait_ticks=read_u64(input); result.lanes.reservations.push_back(std::move(item));
    }
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i)
        result.lanes.waiting.push_back({read_string(input),read_string(input),read_u64(input)});

    result.intersections.lease_ticks=read_u64(input);
    result.intersections.current_tick=read_u64(input);
    result.intersections.tick_initialized=read_flag();
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i) {
        IntersectionMovementDefinition item;
        item.intersection_id=read_string(input); item.movement_id=read_string(input);
        for (std::uint32_t j=0,m=read_count(input); j<m; ++j)
            if (!item.conflict_zone_ids.insert(read_string(input)).second)
                throw std::runtime_error("duplicate intersection conflict zone checkpoint");
        result.intersections.movements.push_back(std::move(item));
    }
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i) {
        IntersectionReservation item;
        item.intersection_id=read_string(input); item.movement_id=read_string(input);
        item.entity_id=read_string(input); item.expires_at_tick=read_u64(input);
        item.priority=static_cast<std::int32_t>(read_u32(input));
        item.consecutive_wait_ticks=read_u64(input);
        result.intersections.reservations.push_back(std::move(item));
    }
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i)
        result.intersections.waiting.push_back({read_string(input),read_string(input),read_u64(input)});

    for (std::uint32_t i=0,n=read_count(input); i<n; ++i)
        result.journey_occupancy.push_back({read_string(input),read_string(input),
            read_string(input),read_string(input)});
    result.progress_stall_threshold=read_u64(input);
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i)
        result.route_progress.push_back({read_string(input),read_u64(input),
            read_double(input),read_u64(input)});
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i) {
        WaitForResourceEdge item;
        item.waiter_id=read_string(input); item.blocker_id=read_string(input);
        const auto kind=read_u8(input);
        if (kind > static_cast<std::uint8_t>(BlockedResourceKind::Intersection))
            throw std::runtime_error("invalid blocked resource kind");
        item.resource_kind=static_cast<BlockedResourceKind>(kind);
        item.resource_id=read_string(input);
        result.pending_wait_edges.push_back(std::move(item));
    }
    for (std::uint32_t i=0,n=read_count(input); i<n; ++i) {
        DeadlockResolutionProposal proposal;
        for (std::uint32_t j=0,m=read_count(input); j<m; ++j)
            proposal.participants.push_back(read_string(input));
        proposal.yielding_entity_id=read_string(input);
        for (std::uint32_t j=0,m=read_count(input); j<m; ++j) {
            const auto kind=read_u8(input);
            if (kind > static_cast<std::uint8_t>(BlockedResourceKind::Intersection))
                throw std::runtime_error("invalid proposal resource kind");
            proposal.blocking_resources.push_back({static_cast<BlockedResourceKind>(kind),read_string(input),read_string(input)});
        }
        for (std::uint32_t j=0,m=read_count(input); j<m; ++j)
            proposal.replacement_lane_requests.push_back({read_string(input),read_string(input),static_cast<std::int32_t>(read_u32(input))});
        for (std::uint32_t j=0,m=read_count(input); j<m; ++j)
            proposal.replacement_intersection_requests.push_back({read_string(input),read_string(input),read_string(input),static_cast<std::int32_t>(read_u32(input))});
        result.pending_proposals.push_back(std::move(proposal));
    }

    LaneTrafficCoordinator lanes(result.lanes.lease_ticks); lanes.restore(result.lanes);
    IntersectionTrafficCoordinator intersections(result.intersections.lease_ticks);
    intersections.restore(result.intersections);
    JourneyReservationManager journeys; journeys.restore(result.journey_occupancy);
    RouteProgressMonitor progress(result.progress_stall_threshold); progress.restore(result.route_progress);
    TrafficDeadlockDetector detector;
    std::vector<WaitForEdge> graph;
    std::set<std::tuple<std::string, std::string, BlockedResourceKind, std::string>> unique_wait_edges;
    std::set<std::pair<std::string, std::string>> unique_graph_edges;
    for (const auto& edge : result.pending_wait_edges) {
        if (edge.waiter_id.empty() || edge.blocker_id.empty()
            || edge.waiter_id == edge.blocker_id || edge.resource_id.empty()
            || (edge.resource_kind != BlockedResourceKind::Lane
                && edge.resource_kind != BlockedResourceKind::Intersection)
            || !unique_wait_edges.emplace(edge.waiter_id, edge.blocker_id,
                edge.resource_kind, edge.resource_id).second)
            throw std::runtime_error("invalid or duplicate pending resource wait edge");
        if (unique_graph_edges.emplace(edge.waiter_id, edge.blocker_id).second)
            graph.push_back({edge.waiter_id, edge.blocker_id});
    }
    (void)detector.detect(graph);
    for (const auto& occupancy : result.journey_occupancy) {
        const auto lane = std::find_if(result.lanes.reservations.begin(), result.lanes.reservations.end(),
            [&occupancy](const LaneReservation& item) { return item.entity_id == occupancy.entity_id && item.lane_id == occupancy.lane_id; });
        if (lane == result.lanes.reservations.end()) throw std::runtime_error("journey occupancy has no live lane reservation");
        if (!occupancy.intersection_id.empty()) {
            const auto intersection = std::find_if(result.intersections.reservations.begin(), result.intersections.reservations.end(),
                [&occupancy](const IntersectionReservation& item) { return item.entity_id == occupancy.entity_id
                    && item.intersection_id == occupancy.intersection_id && item.movement_id == occupancy.movement_id; });
            if (intersection == result.intersections.reservations.end()) throw std::runtime_error("journey occupancy has no live intersection reservation");
        }
    }
    for (const auto& proposal : result.pending_proposals) {
        if (proposal.participants.empty() || proposal.yielding_entity_id.empty()
            || !std::is_sorted(proposal.participants.begin(), proposal.participants.end())
            || std::adjacent_find(proposal.participants.begin(), proposal.participants.end())
                != proposal.participants.end()
            || std::any_of(proposal.participants.begin(), proposal.participants.end(),
                [](const std::string& participant) { return participant.empty(); })
            || !std::binary_search(proposal.participants.begin(), proposal.participants.end(),
                proposal.yielding_entity_id))
            throw std::runtime_error("invalid durable deadlock proposal identity");
        for (const auto& resource : proposal.blocking_resources) {
            if (resource.resource_id.empty() || resource.current_owner_id.empty()
                || (resource.kind != BlockedResourceKind::Lane
                    && resource.kind != BlockedResourceKind::Intersection))
                throw std::runtime_error("invalid durable deadlock blocking resource");
        }
        for (const auto& request : proposal.replacement_lane_requests)
            if (request.entity_id != proposal.yielding_entity_id || request.lane_id.empty())
                throw std::runtime_error("invalid durable replacement lane request");
        for (const auto& request : proposal.replacement_intersection_requests)
            if (request.entity_id != proposal.yielding_entity_id || request.intersection_id.empty()
                || request.movement_id.empty())
                throw std::runtime_error("invalid durable replacement intersection request");
    }
    // A checkpoint is a single framed record. Reject concatenated records and
    // trailing garbage instead of silently accepting an ambiguous prefix.
    if (input.peek() != std::char_traits<char>::eof())
        throw std::runtime_error("trailing data after traffic recovery checkpoint");
    return result;
}

} // namespace simreality
