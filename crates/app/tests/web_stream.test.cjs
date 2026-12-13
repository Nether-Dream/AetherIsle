/*
Project Path  ->  HermesAgent :: crates/app/tests/web_stream.test.cjs :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 21:50:00 Sun
*/
"use strict";

const test = require( "node:test" );
const assert = require( "node:assert/strict" );
const fs = require( "node:fs" );
const path = require( "node:path" );
const vm = require( "node:vm" );

const source = fs.readFileSync( path.resolve( __dirname, "../../../assets/web/app.js" ), "utf8" );
const start = source.indexOf( "async function consumeEvents(" );
const end = source.indexOf( "\nasync function sendMessage(", start );
assert.ok( start >= 0 && end > start );
const consumeEvents = vm.runInNewContext( source.slice( start, end ) + "\nconsumeEvents;", { TextDecoder, Uint8Array, Error, JSON } );

function responseFrom( parts ) {
	return { body: new ReadableStream( { start( controller ) { for( const part of parts ) { controller.enqueue( part ); } controller.close(); } } ) };
}

test( "SSE handles every UTF-8 byte boundary, CRLF, comments and whitespace deltas", async () => {
	const frames = ": heartbeat\r\n\r\ndata: {\"type\":\"text_delta\",\"text\":\"中文\"}\r\n\r\ndata: {\"type\":\"text_delta\",\"text\":\" \\n \"}\r\n\r\ndata: {\"type\":\"completed\",\"text\":\"中文 \\n \"}\r\n\r\n";
	const bytes = new TextEncoder().encode( frames );
	for( const chunkSize of [ 1, 2, 3, 7, 32, bytes.length ] ) {
		const parts = [];
		for( let offset = 0; offset < bytes.length; offset += chunkSize ) { parts.push( bytes.slice( offset, offset + chunkSize ) ); }
		const events = [];
		await consumeEvents( responseFrom( parts ), ( event ) => events.push( event ) );
		assert.equal( events.length, 3 );
		assert.equal( events[ 0 ].text + events[ 1 ].text, events[ 2 ].text );
		assert.equal( events[ 2 ].text, "中文 \n " );
	}
} );

test( "SSE joins data lines and flushes the final decoded fragment", async () => {
	const bytes = new TextEncoder().encode( "data: {\"type\":\"completed\",\ndata: \"text\":\"ok\"}" );
	const events = [];
	await consumeEvents( responseFrom( [ bytes ] ), ( event ) => events.push( event ) );
	assert.equal( events.length, 1 );
	assert.equal( events[ 0 ].text, "ok" );
} );

test( "SSE rejects malformed JSON, truncated UTF-8 and transport errors", async () => {
	await assert.rejects( consumeEvents( responseFrom( [ new TextEncoder().encode( "data: {broken}\n\n" ) ] ), () => {} ) );
	await assert.rejects( consumeEvents( responseFrom( [ new Uint8Array( [ 0xe4, 0xb8 ] ) ] ), () => {} ) );
	const response = { body: new ReadableStream( { start( controller ) { controller.error( new Error( "connection lost" ) ); } } ) };
	await assert.rejects( consumeEvents( response, () => {} ), /connection lost/ );
} );

test( "session dates consume Unix milliseconds without converting them again", () => {
	const dateStart = source.indexOf( "function displayDate(" );
	const dateEnd = source.indexOf( "\nfunction renderSessions(", dateStart );
	assert.ok( dateStart >= 0 && dateEnd > dateStart );
	const utcIntl = {
		DateTimeFormat: class {
			constructor( locale, options ) { return new Intl.DateTimeFormat( locale, { ...options, timeZone: "UTC" } ); }
		},
	};
	const displayDate = vm.runInNewContext( source.slice( dateStart, dateEnd ) + "\ndisplayDate;", { Date, Number, Intl: utcIntl } );
	const milliseconds = 1792937530477;
	const expected = new Intl.DateTimeFormat( "zh-CN", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", timeZone: "UTC" } ).format( new Date( milliseconds ) );
	assert.equal( displayDate( milliseconds ), expected );
	assert.equal( displayDate( Number.NaN ), "" );
	assert.notEqual( displayDate( milliseconds ), displayDate( milliseconds * 1000 ) );
} );

