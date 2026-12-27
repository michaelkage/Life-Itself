use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use sre_config::GameplayConfig;

use crate::WorldError;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HotelRoom {
    pub id: u64,
    pub nightly_rate_minor: u64,
    pub capacity: u16,
    pub accessible: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HotelReservationRequest {
    pub booking_id: u64,
    pub guest_id: u64,
    pub room_id: u64,
    pub guest_count: u16,
    pub nights: u16,
    pub arrival_tick: u64,
    pub departure_tick: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum HotelBookingState {
    Reserved,
    CheckedIn,
    CheckedOut,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HotelBooking {
    pub id: u64,
    pub guest_id: u64,
    pub room_id: u64,
    pub guest_count: u16,
    pub nights: u16,
    pub total_minor: u64,
    pub arrival_tick: u64,
    pub departure_tick: u64,
    pub state: HotelBookingState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum HotelEvent {
    Reserved { booking_id: u64, guest_id: u64, room_id: u64, total_minor: u64 },
    CheckedIn { booking_id: u64, guest_id: u64 },
    Rested { booking_id: u64, guest_id: u64, hours: u16, fatigue_after_permille: u16 },
    CheckedOut { booking_id: u64, guest_id: u64 },
    Cancelled { booking_id: u64 },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Hotel {
    rooms: BTreeMap<u64, HotelRoom>,
    bookings: BTreeMap<u64, HotelBooking>,
}

impl Hotel {
    pub fn add_room(&mut self, room: HotelRoom) -> Result<(), WorldError> {
        if room.capacity == 0 || room.nightly_rate_minor == 0 {
            return Err(WorldError::InvalidCapacity);
        }
        if self.rooms.contains_key(&room.id) {
            return Err(WorldError::ConflictingIdentifier);
        }
        self.rooms.insert(room.id, room);
        Ok(())
    }

    pub fn booking(&self, id: u64) -> Option<&HotelBooking> {
        self.bookings.get(&id)
    }

    pub fn reserve(
        &mut self,
        config: &GameplayConfig,
        request: HotelReservationRequest,
    ) -> Result<HotelEvent, WorldError> {
        let HotelReservationRequest { booking_id, guest_id, room_id, guest_count, nights, arrival_tick, departure_tick } = request;
        if !config.enable_hotel_lodging {
            return Err(WorldError::FeatureDisabled("hotel lodging"));
        }
        if arrival_tick >= departure_tick || guest_count == 0 || nights == 0 {
            return Err(WorldError::InvalidTimeRange);
        }
        if self.bookings.contains_key(&booking_id) {
            return Err(WorldError::ConflictingIdentifier);
        }
        let room = self.rooms.get(&room_id).ok_or(WorldError::UnknownEntity(room_id))?;
        if guest_count > room.capacity {
            return Err(WorldError::CapacityExceeded);
        }
        let total_minor = room.nightly_rate_minor.checked_mul(u64::from(nights))
            .ok_or(WorldError::InvalidValue)?;
        let overlapping = self.bookings.values().any(|booking| {
            booking.room_id == room_id
                && matches!(booking.state, HotelBookingState::Reserved | HotelBookingState::CheckedIn)
                && arrival_tick < booking.departure_tick
                && booking.arrival_tick < departure_tick
        });
        if overlapping {
            return Err(WorldError::Occupied(room_id));
        }
        self.bookings.insert(booking_id, HotelBooking {
            id: booking_id, guest_id, room_id, guest_count, nights, total_minor, arrival_tick, departure_tick,
            state: HotelBookingState::Reserved,
        });
        Ok(HotelEvent::Reserved { booking_id, guest_id, room_id, total_minor })
    }

    pub fn check_in(&mut self, booking_id: u64, now_tick: u64) -> Result<HotelEvent, WorldError> {
        let booking = self.bookings.get_mut(&booking_id).ok_or(WorldError::UnknownEntity(booking_id))?;
        if booking.state != HotelBookingState::Reserved
            || now_tick < booking.arrival_tick || now_tick >= booking.departure_tick {
            return Err(WorldError::InvalidTransition);
        }
        booking.state = HotelBookingState::CheckedIn;
        Ok(HotelEvent::CheckedIn { booking_id, guest_id: booking.guest_id })
    }

    pub fn rest(
        &self,
        config: &GameplayConfig,
        booking_id: u64,
        hours: u16,
        fatigue_before_permille: u16,
    ) -> Result<SleepRecovery, WorldError> {
        if !config.enable_dynamic_sleep {
            return Err(WorldError::FeatureDisabled("dynamic sleep"));
        }
        if hours == 0 || fatigue_before_permille > 1000 {
            return Err(WorldError::InvalidValue);
        }
        let booking = self.bookings.get(&booking_id).ok_or(WorldError::UnknownEntity(booking_id))?;
        if booking.state != HotelBookingState::CheckedIn {
            return Err(WorldError::InvalidTransition);
        }
        let recovery = u32::from(hours).saturating_mul(125).min(u32::from(fatigue_before_permille));
        let after = fatigue_before_permille - recovery as u16;
        Ok(SleepRecovery {
            event: HotelEvent::Rested {
                booking_id, guest_id: booking.guest_id, hours, fatigue_after_permille: after,
            },
            fatigue_after_permille: after,
        })
    }

    pub fn check_out(&mut self, booking_id: u64) -> Result<HotelEvent, WorldError> {
        let booking = self.bookings.get_mut(&booking_id).ok_or(WorldError::UnknownEntity(booking_id))?;
        if booking.state != HotelBookingState::CheckedIn {
            return Err(WorldError::InvalidTransition);
        }
        booking.state = HotelBookingState::CheckedOut;
        Ok(HotelEvent::CheckedOut { booking_id, guest_id: booking.guest_id })
    }

    pub fn cancel(&mut self, booking_id: u64) -> Result<HotelEvent, WorldError> {
        let booking = self.bookings.get_mut(&booking_id).ok_or(WorldError::UnknownEntity(booking_id))?;
        if !matches!(booking.state, HotelBookingState::Reserved) {
            return Err(WorldError::InvalidTransition);
        }
        booking.state = HotelBookingState::Cancelled;
        Ok(HotelEvent::Cancelled { booking_id })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SleepRecovery {
    pub event: HotelEvent,
    pub fatigue_after_permille: u16,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MenuItem {
    pub id: u64,
    pub name: String,
    pub price_minor: u64,
    pub preparation_ticks: u32,
    pub available: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub id: u64,
    pub seats: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RestaurantOrderRequest {
    pub order_id: u64,
    pub customer_id: u64,
    pub table_id: u64,
    pub item_id: u64,
    pub quantity: u16,
    pub party_size: u16,
    pub tick: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RestaurantOrderState {
    Placed,
    Accepted,
    Preparing,
    Served,
    Completed,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RestaurantOrder {
    pub id: u64,
    pub customer_id: u64,
    pub table_id: u64,
    pub item_id: u64,
    pub quantity: u16,
    pub party_size: u16,
    pub total_minor: u64,
    pub state: RestaurantOrderState,
    pub placed_tick: u64,
    pub ready_tick: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RestaurantEvent {
    OrderPlaced { order_id: u64, customer_id: u64, total_minor: u64 },
    OrderAccepted { order_id: u64 },
    PreparationStarted { order_id: u64, ready_tick: u64 },
    OrderServed { order_id: u64 },
    OrderCompleted { order_id: u64 },
    OrderCancelled { order_id: u64 },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Restaurant {
    menu: BTreeMap<u64, MenuItem>,
    tables: BTreeMap<u64, Table>,
    occupied_tables: BTreeMap<u64, u64>,
    orders: BTreeMap<u64, RestaurantOrder>,
}

impl Restaurant {
    pub fn add_menu_item(&mut self, item: MenuItem) -> Result<(), WorldError> {
        if item.name.trim().is_empty() || item.price_minor == 0 || item.preparation_ticks == 0 {
            return Err(WorldError::InvalidValue);
        }
        if self.menu.contains_key(&item.id) {
            return Err(WorldError::ConflictingIdentifier);
        }
        self.menu.insert(item.id, item);
        Ok(())
    }

    pub fn add_table(&mut self, table: Table) -> Result<(), WorldError> {
        if table.seats == 0 {
            return Err(WorldError::InvalidCapacity);
        }
        if self.tables.contains_key(&table.id) {
            return Err(WorldError::ConflictingIdentifier);
        }
        self.tables.insert(table.id, table);
        Ok(())
    }

    pub fn place_order(
        &mut self,
        config: &GameplayConfig,
        request: RestaurantOrderRequest,
    ) -> Result<RestaurantEvent, WorldError> {
        let RestaurantOrderRequest { order_id, customer_id, table_id, item_id, quantity, party_size, tick } = request;
        if !config.enable_restaurant_interiors {
            return Err(WorldError::FeatureDisabled("restaurant interiors"));
        }
        if quantity == 0 || party_size == 0 {
            return Err(WorldError::InvalidValue);
        }
        if self.orders.contains_key(&order_id) {
            return Err(WorldError::ConflictingIdentifier);
        }
        let table = self.tables.get(&table_id).ok_or(WorldError::UnknownEntity(table_id))?;
        if party_size > table.seats {
            return Err(WorldError::CapacityExceeded);
        }
        if self.occupied_tables.contains_key(&table_id) {
            return Err(WorldError::Occupied(table_id));
        }
        let item = self.menu.get(&item_id).ok_or(WorldError::UnknownEntity(item_id))?;
        if !item.available {
            return Err(WorldError::Unavailable(item_id));
        }
        let total = item.price_minor.checked_mul(u64::from(quantity)).ok_or(WorldError::InvalidValue)?;
        self.occupied_tables.insert(table_id, customer_id);
        self.orders.insert(order_id, RestaurantOrder {
            id: order_id, customer_id, table_id, item_id, quantity, party_size, total_minor: total,
            state: RestaurantOrderState::Placed, placed_tick: tick, ready_tick: None,
        });
        Ok(RestaurantEvent::OrderPlaced { order_id, customer_id, total_minor: total })
    }

    pub fn advance_order(
        &mut self,
        order_id: u64,
        next: RestaurantOrderState,
        tick: u64,
    ) -> Result<RestaurantEvent, WorldError> {
        let order = self.orders.get_mut(&order_id).ok_or(WorldError::UnknownEntity(order_id))?;
        let event = match (order.state, next) {
            (RestaurantOrderState::Placed, RestaurantOrderState::Accepted) => {
                order.state = next;
                RestaurantEvent::OrderAccepted { order_id }
            }
            (RestaurantOrderState::Accepted, RestaurantOrderState::Preparing) => {
                let item = self.menu.get(&order.item_id).ok_or(WorldError::UnknownEntity(order.item_id))?;
                let ready_tick = tick.checked_add(u64::from(item.preparation_ticks)).ok_or(WorldError::InvalidValue)?;
                order.state = next;
                order.ready_tick = Some(ready_tick);
                RestaurantEvent::PreparationStarted { order_id, ready_tick }
            }
            (RestaurantOrderState::Preparing, RestaurantOrderState::Served)
                if order.ready_tick.is_some_and(|ready| tick >= ready) =>
            {
                order.state = next;
                RestaurantEvent::OrderServed { order_id }
            }
            (RestaurantOrderState::Served, RestaurantOrderState::Completed) => {
                order.state = next;
                self.occupied_tables.remove(&order.table_id);
                RestaurantEvent::OrderCompleted { order_id }
            }
            (RestaurantOrderState::Placed | RestaurantOrderState::Accepted, RestaurantOrderState::Cancelled) => {
                order.state = next;
                self.occupied_tables.remove(&order.table_id);
                RestaurantEvent::OrderCancelled { order_id }
            }
            _ => return Err(WorldError::InvalidTransition),
        };
        Ok(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotel_reservations_prevent_overlapping_room_bookings() {
        let config = GameplayConfig::default();
        let mut hotel = Hotel::default();
        hotel.add_room(HotelRoom { id: 1, nightly_rate_minor: 10_000, capacity: 2, accessible: true }).unwrap();
        assert_eq!(hotel.reserve(&config, HotelReservationRequest { booking_id: 10, guest_id: 7, room_id: 1, guest_count: 2, nights: 3, arrival_tick: 100, departure_tick: 200 }).unwrap(), HotelEvent::Reserved { booking_id: 10, guest_id: 7, room_id: 1, total_minor: 30_000 });
        assert_eq!(hotel.reserve(&config, HotelReservationRequest { booking_id: 11, guest_id: 8, room_id: 1, guest_count: 1, nights: 1, arrival_tick: 150, departure_tick: 250 }), Err(WorldError::Occupied(1)));
        assert_eq!(hotel.reserve(&config, HotelReservationRequest { booking_id: 12, guest_id: 8, room_id: 1, guest_count: 3, nights: 1, arrival_tick: 150, departure_tick: 250 }), Err(WorldError::CapacityExceeded));
        hotel.check_in(10, 100).unwrap();
        let rest = hotel.rest(&config, 10, 4, 900).unwrap();
        assert_eq!(rest.fatigue_after_permille, 400);
        hotel.check_out(10).unwrap();
        hotel.reserve(&config, HotelReservationRequest { booking_id: 11, guest_id: 8, room_id: 1, guest_count: 1, nights: 1, arrival_tick: 200, departure_tick: 250 }).unwrap();
    }

    #[test]
    fn restaurant_orders_follow_a_valid_service_lifecycle() {
        let config = GameplayConfig::default();
        let mut restaurant = Restaurant::default();
        restaurant.add_menu_item(MenuItem {
            id: 1, name: "Soup".into(), price_minor: 1500, preparation_ticks: 5, available: true,
        }).unwrap();
        restaurant.add_table(Table { id: 2, seats: 4 }).unwrap();
        assert_eq!(restaurant.place_order(&config, RestaurantOrderRequest { order_id: 3, customer_id: 8, table_id: 2, item_id: 1, quantity: 2, party_size: 3, tick: 10 }).unwrap(),
            RestaurantEvent::OrderPlaced { order_id: 3, customer_id: 8, total_minor: 3000 });
        assert_eq!(restaurant.place_order(&config, RestaurantOrderRequest { order_id: 5, customer_id: 8, table_id: 2, item_id: 1, quantity: 1, party_size: 5, tick: 10 }), Err(WorldError::CapacityExceeded));
        restaurant.advance_order(3, RestaurantOrderState::Accepted, 11).unwrap();
        assert_eq!(restaurant.advance_order(3, RestaurantOrderState::Preparing, 12).unwrap(),
            RestaurantEvent::PreparationStarted { order_id: 3, ready_tick: 17 });
        assert_eq!(restaurant.advance_order(3, RestaurantOrderState::Served, 16), Err(WorldError::InvalidTransition));
        restaurant.advance_order(3, RestaurantOrderState::Served, 17).unwrap();
        restaurant.advance_order(3, RestaurantOrderState::Completed, 18).unwrap();
        assert_eq!(restaurant.place_order(&config, RestaurantOrderRequest { order_id: 4, customer_id: 9, table_id: 2, item_id: 1, quantity: 1, party_size: 1, tick: 20 }).unwrap(),
            RestaurantEvent::OrderPlaced { order_id: 4, customer_id: 9, total_minor: 1500 });
    }

    #[test]
    fn hotel_feature_gate_blocks_reservations() {
        let config = GameplayConfig { enable_hotel_lodging: false, ..GameplayConfig::default() };
        let mut hotel = Hotel::default();
        hotel.add_room(HotelRoom { id: 1, nightly_rate_minor: 10_000, capacity: 1, accessible: false }).unwrap();
        assert_eq!(hotel.reserve(&config, HotelReservationRequest { booking_id: 1, guest_id: 2, room_id: 1, guest_count: 1, nights: 1, arrival_tick: 0, departure_tick: 10 }), Err(WorldError::FeatureDisabled("hotel lodging")));
    }

    #[test]
    fn disabled_restaurant_feature_blocks_orders() {
        let config = GameplayConfig { enable_restaurant_interiors: false, ..GameplayConfig::default() };
        let mut restaurant = Restaurant::default();
        assert_eq!(restaurant.place_order(&config, RestaurantOrderRequest { order_id: 1, customer_id: 2, table_id: 3, item_id: 4, quantity: 1, party_size: 1, tick: 0 }),
            Err(WorldError::FeatureDisabled("restaurant interiors")));
    }
}
