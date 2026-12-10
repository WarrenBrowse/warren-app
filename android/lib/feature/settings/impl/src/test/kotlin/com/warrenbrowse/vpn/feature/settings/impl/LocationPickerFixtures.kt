package com.warrenbrowse.vpn.feature.settings.impl

import com.warrenbrowse.vpn.lib.repository.ExitPin
import com.warrenbrowse.vpn.lib.repository.WarrenRelaySummary

// What the picker row tests share: a relay of the catalogue, the rows the picker builds from it,
// and a small catalogue of two cities.

internal fun relay(
    exitId: String,
    country: String,
    city: String,
    active: Boolean = true,
    name: String? = null,
) =
    WarrenRelaySummary(
        exitId = exitId,
        exitPubkeyHex = exitId.padEnd(64, 'a'),
        endpoint = "10.0.0.1:443",
        country = country,
        city = city,
        active = active,
        weight = 1,
        name = name,
    )

internal fun rows(
    relays: List<WarrenRelaySummary>,
    query: String = "",
    recents: List<WarrenRelaySummary> = emptyList(),
    recentScopes: List<ExitPin> = emptyList(),
    customLists: Map<String, List<ExitPin>> = emptyMap(),
    exitPin: ExitPin = ExitPin.Automatic,
    expandedCountries: Set<String> = emptySet(),
    expandedCities: Set<String> = emptySet(),
    expandedLists: Set<String> = emptySet(),
) =
    buildPickerRows(
        query = query,
        recents = recentPlaces(recents.map { ExitPin.Exit(it.exitId) } + recentScopes, relays),
        customLists = visibleCustomLists(customLists, relays, query),
        byCountry = byCountry(relays),
        exitPin = exitPin,
        expanded = ExpandedKeys(expandedCountries, expandedCities, expandedLists),
    )

internal fun List<PickerRow>.saved(section: ExitSection) =
    filterIsInstance<PickerRow.SavedRow>().filter { it.section == section }

internal val catalogue =
    listOf(
        relay("de1", "DE", "Frankfurt", name = "de-fra-bveh1"),
        relay("de2", "DE", "Frankfurt", name = "de-fra-bveh2"),
        relay("fr1", "FR", "Paris"),
        relay("se1", "SE", "Malmo"),
    )

private fun byCountry(
    relays: List<WarrenRelaySummary>,
): Map<String, Map<String, List<WarrenRelaySummary>>> =
    relays.groupBy { it.country }.mapValues { (_, rs) -> rs.groupBy { it.city } }
