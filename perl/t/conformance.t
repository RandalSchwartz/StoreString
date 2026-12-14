#!/usr/bin/env perl
use strict;
use warnings;
use 5.014;

use File::Spec;
use FindBin qw($Bin);
use JSON::PP qw(decode_json);
use Scalar::Util qw(blessed);
use Test::More;

use StoreString qw(parse stringify parse_chunks stringify_chunks);

my $conformance_dir = File::Spec->catdir($Bin, File::Spec->updir, File::Spec->updir, 'conformance');

sub read_json_file {
  my ($filename) = @_;
  my $path = File::Spec->catfile($conformance_dir, $filename);
  open my $fh, '<:raw', $path or die "Cannot open $path: $!";
  local $/;
  my $raw = <$fh>;
  close $fh;
  return decode_json($raw);
}

sub to_tagged {
  my ($v) = @_;
  return { type => 'nil' } if !defined $v;

  if (blessed($v)) {
    if ($v->isa('StoreString::Bool')) {
      return { type => 'bool', value => $v ? JSON::PP::true : JSON::PP::false };
    }
    if ($v->isa('StoreString::Char')) {
      return { type => 'char', value => $v->char };
    }
    if ($v->isa('StoreString::Symbol')) {
      return { type => 'symbol', value => $v->name };
    }
    if ($v->isa('StoreString::Bytes')) {
      return { type => 'bytes', value => [ @{ $v->bytes } ] };
    }
    if ($v->isa('StoreString::Association')) {
      return { type => 'assoc', key => to_tagged($v->key), value => to_tagged($v->value) };
    }
    if ($v->isa('StoreString::Point')) {
      return { type => 'point', x => to_tagged($v->x), y => to_tagged($v->y) };
    }
    if ($v->isa('StoreString::Set')) {
      return { type => 'set', value => [ map { to_tagged($_) } @{ $v->items } ] };
    }
    if ($v->isa('StoreString::Dict')) {
      return {
        type    => 'dict',
        entries => [ map { [ to_tagged($_->[0]), to_tagged($_->[1]) ] } @{ $v->entries } ],
      };
    }
    if ($v->isa('StoreString::Record')) {
      my %fields;
      for my $k (keys %{ $v->fields }) {
        $fields{$k} = to_tagged($v->fields->{$k});
      }
      return { type => 'record', class => $v->class_name, fields => \%fields };
    }
    die "Unexpected blessed value: " . ref($v);
  }

  if (ref($v) eq 'ARRAY') {
    return { type => 'array', value => [ map { to_tagged($_) } @$v ] };
  }

  if (!ref($v)) {
    my $kind = StoreString::_scalar_kind($v);
    return { type => 'int',    value => $v } if $kind eq 'int';
    return { type => 'float',  value => $v } if $kind eq 'float';
    return { type => 'string', value => $v };
  }

  die "Unexpected value type: " . ref($v);
}

# 1. Valid expressions + round-trip
my $valid_cases = read_json_file('valid.json');
for my $tc (@$valid_cases) {
  subtest "valid: $tc->{name}" => sub {
    my $parsed = parse($tc->{input});
    my $tagged = to_tagged($parsed);
    is_deeply($tagged, $tc->{expected}, 'parsed value matches expected');

    my $encoded  = stringify($parsed);
    my $reparsed = parse($encoded);
    is_deeply(to_tagged($reparsed), $tagged, 'round-trip stringify -> parse matches');
  };
}

# 2. Invalid / forbidden expressions
my $invalid_cases = read_json_file('invalid.json');
for my $tc (@$invalid_cases) {
  subtest "invalid: $tc->{name}" => sub {
    my $ok = eval { parse($tc->{input}); 1 };
    my $err = $@;
    ok(!$ok, 'parse rejects invalid input');
    ok(blessed($err) && $err->isa('StoreString::Error'), 'error is StoreString::Error')
      or diag("Got error: $err");
  };
}

# 3. Chunk framing + round-trip
my $chunk_cases = read_json_file('chunks.json');
for my $tc (@$chunk_cases) {
  subtest "chunks: $tc->{name}" => sub {
    my $frames = parse_chunks($tc->{input});
    my $actual = [
      map {
        {
          header => defined $_->header ? to_tagged($_->header) : undef,
          value  => to_tagged($_->value),
        }
      } @$frames
    ];
    is_deeply($actual, $tc->{expected}, 'parsed chunks match expected');

    my $encoded  = stringify_chunks($frames);
    my $reparsed = [
      map {
        {
          header => defined $_->header ? to_tagged($_->header) : undef,
          value  => to_tagged($_->value),
        }
      } @{ parse_chunks($encoded) }
    ];
    is_deeply($reparsed, $actual, 'round-trip stringify_chunks -> parse_chunks matches');
  };
}

# 4. Truncated trailing chunk rejection
subtest 'chunks: rejects truncated trailing chunk' => sub {
  my $ok = eval { parse_chunks("#(1 2)! Dictionary new at: #a put: 1"); 1 };
  my $err = $@;
  ok(!$ok, 'parse_chunks rejects truncated chunk');
  ok(blessed($err) && $err->isa('StoreString::Error'), 'error is StoreString::Error')
    or diag("Got error: $err");
};

done_testing();
