package StoreString;

use strict;
use warnings;
use 5.014;

use B ();
use Exporter 'import';
use Scalar::Util qw(blessed);

our $VERSION = '0.1.0';
our @EXPORT_OK = qw(
  parse
  stringify
  parse_chunks
  stringify_chunks
  TRUE
  FALSE
);

# ---------------------------------------------------------------------------
# Value and Error classes
# ---------------------------------------------------------------------------

{
  package StoreString::Error;
  use strict;
  use warnings;
  use overload
    '""'     => sub {
      my ($self) = @_;
      return defined $self->{pos}
        ? "$self->{message} (at offset $self->{pos})"
        : $self->{message};
    },
    fallback => 1;

  sub new {
    my ($class, $message, $pos) = @_;
    return bless { message => $message, pos => $pos }, $class;
  }

  sub message { $_[0]->{message} }
  sub pos     { $_[0]->{pos} }
}

{
  package StoreString::Bool;
  use strict;
  use warnings;
  use overload
    bool     => sub { ${ $_[0] } ? 1 : 0 },
    '""'     => sub { ${ $_[0] } ? 'true' : 'false' },
    '0+'     => sub { ${ $_[0] } ? 1 : 0 },
    fallback => 1;

  my $TRUE  = bless \(my $t = 1), __PACKAGE__;
  my $FALSE = bless \(my $f = 0), __PACKAGE__;

  sub true  { $TRUE }
  sub false { $FALSE }
}

sub TRUE  () { StoreString::Bool->true }
sub FALSE () { StoreString::Bool->false }

{
  package StoreString::Symbol;
  use strict;
  use warnings;
  use overload
    '""'     => sub { '#' . $_[0]->{name} },
    fallback => 1;

  sub new  { my ($class, $name) = @_; bless { name => "$name" }, $class }
  sub name { $_[0]->{name} }
}

{
  package StoreString::Char;
  use strict;
  use warnings;
  use overload
    '""'     => sub { '$' . $_[0]->{char} },
    fallback => 1;

  sub new  { my ($class, $char) = @_; bless { char => "$char" }, $class }
  sub char { $_[0]->{char} }
}

{
  package StoreString::Bytes;
  use strict;
  use warnings;

  sub new {
    my ($class, $bytes) = @_;
    my @copy = map { int($_) } @{ $bytes || [] };
    return bless { bytes => \@copy }, $class;
  }

  sub bytes     { $_[0]->{bytes} }
  sub as_string { pack('C*', @{ $_[0]->{bytes} }) }
}

{
  package StoreString::Association;
  use strict;
  use warnings;

  sub new   { my ($class, $key, $value) = @_; bless { key => $key, value => $value }, $class }
  sub key   { $_[0]->{key} }
  sub value { $_[0]->{value} }
}

{
  package StoreString::Point;
  use strict;
  use warnings;

  sub new { my ($class, $x, $y) = @_; bless { x => $x, y => $y }, $class }
  sub x   { $_[0]->{x} }
  sub y   { $_[0]->{y} }
}

{
  package StoreString::Set;
  use strict;
  use warnings;

  sub new {
    my ($class, @initial) = @_;
    my $self = bless { items => [], seen => {} }, $class;
    $self->add($_) for @initial;
    return $self;
  }

  sub add {
    my ($self, $item) = @_;
    my $sig = StoreString::stringify($item);
    if (!$self->{seen}{$sig}++) {
      push @{ $self->{items} }, $item;
    }
    return $item;
  }

  sub items { $_[0]->{items} }
}

{
  package StoreString::Dict;
  use strict;
  use warnings;

  sub new {
    my ($class, $entries) = @_;
    my $self = bless { entries => [], index => {} }, $class;
    if ($entries) {
      for my $pair (@$entries) {
        $self->set($pair->[0], $pair->[1]);
      }
    }
    return $self;
  }

  sub set {
    my ($self, $key, $value) = @_;
    my $sig = StoreString::stringify($key);
    if (exists $self->{index}{$sig}) {
      my $idx = $self->{index}{$sig};
      $self->{entries}[$idx][1] = $value;
    } else {
      $self->{index}{$sig} = scalar @{ $self->{entries} };
      push @{ $self->{entries} }, [ $key, $value ];
    }
    return $value;
  }

  sub entries { $_[0]->{entries} }
}

{
  package StoreString::Record;
  use strict;
  use warnings;

  sub new {
    my ($class, $class_name, $fields, $field_order) = @_;
    my %f = %{ $fields || {} };
    my @order = $field_order ? @$field_order : sort keys %f;
    return bless {
      class_name  => $class_name,
      fields      => \%f,
      field_order => \@order,
    }, $class;
  }

  sub class_name  { $_[0]->{class_name} }
  sub fields      { $_[0]->{fields} }
  sub field_order { $_[0]->{field_order} }

  sub set_field {
    my ($self, $name, $value) = @_;
    if (!exists $self->{fields}{$name}) {
      push @{ $self->{field_order} }, $name;
    }
    $self->{fields}{$name} = $value;
    return $value;
  }
}

{
  package StoreString::Chunk;
  use strict;
  use warnings;

  sub new    { my ($class, $value, $header) = @_; bless { header => $header, value => $value }, $class }
  sub header { $_[0]->{header} }
  sub value  { $_[0]->{value} }
}

{
  package StoreString::_ClassRef;
  use strict;
  use warnings;

  sub new  { my ($class, $name) = @_; bless { name => $name }, $class }
  sub name { $_[0]->{name} }
}

# ---------------------------------------------------------------------------
# Internal helpers
# ---------------------------------------------------------------------------

sub _error {
  my ($message, $pos) = @_;
  die StoreString::Error->new($message, $pos);
}

sub _is_ident_start {
  my ($c) = @_;
  return defined $c && $c =~ /\A[A-Za-z_]\z/;
}

sub _is_ident_part {
  my ($c) = @_;
  return defined $c && $c =~ /\A[A-Za-z0-9_]\z/;
}

sub _is_digit {
  my ($c) = @_;
  return defined $c && $c =~ /\A[0-9]\z/;
}

sub _is_upper {
  my ($c) = @_;
  return defined $c && $c =~ /\A[A-Z]\z/;
}

sub _is_ws {
  my ($c) = @_;
  return defined $c && ($c eq ' ' || $c eq "\t" || $c eq "\r" || $c eq "\n");
}

# Inspect Perl SV flags to distinguish numeric scalars (int vs float) from strings.
sub _scalar_kind {
  my ($val) = @_;
  my $flags = B::svref_2object(\$val)->FLAGS;
  my $is_str = $flags & B::SVp_POK;
  my $is_int = $flags & B::SVp_IOK;
  my $is_num = $flags & B::SVp_NOK;
  return 'string' if $is_str && !($is_int || $is_num);
  return 'int'    if $is_int && !$is_str;
  return 'float'  if $is_num && !$is_str;
  return 'string';
}

sub _is_finite {
  my ($num) = @_;
  # NaN != NaN; Inf - Inf is NaN
  return ($num == $num) && (($num - $num) == 0);
}

# ---------------------------------------------------------------------------
# Tokenizer
# ---------------------------------------------------------------------------

my $IDENT_SYMBOL_RE  = qr/\A(?:[A-Za-z_][A-Za-z0-9_]*|(?:[A-Za-z_][A-Za-z0-9_]*:)+)\z/;
my $WITH_SELECTOR_RE = qr/\A(?:with:){1,4}\z/;

sub _tokenize {
  my ($src) = @_;
  _error('Input must be a defined string', 0) if !defined $src;

  my @tokens;
  my $i = 0;
  my $n = length($src);

  while ($i < $n) {
    my $c = substr($src, $i, 1);

    if (_is_ws($c)) {
      $i++;
      next;
    }

    # Smalltalk comment "..." ("" escapes ")
    if ($c eq '"') {
      my $start = $i++;
      my $closed = 0;
      while ($i < $n) {
        if (substr($src, $i, 1) eq '"') {
          if ($i + 1 < $n && substr($src, $i + 1, 1) eq '"') {
            $i += 2;
            next;
          }
          $i++;
          $closed = 1;
          last;
        }
        $i++;
      }
      _error('Unterminated comment', $start) if !$closed;
      next;
    }

    # Forbidden tokens
    if ($c eq '[' || $c eq ']' || $c eq '^' || $c eq '|' || $c eq '{' || $c eq '}') {
      _error("Forbidden token '$c'", $i);
    }
    if ($c eq ':' && $i + 1 < $n && substr($src, $i + 1, 1) eq '=') {
      _error("Forbidden assignment ':='", $i);
    }

    # Punctuation
    if ($c eq '(' || $c eq ')' || $c eq ';') {
      push @tokens, { type => $c, value => $c, pos => $i++ };
      next;
    }

    # Binary operators -> and @
    if ($c eq '-' && $i + 1 < $n && substr($src, $i + 1, 1) eq '>') {
      push @tokens, { type => 'BINOP', value => '->', pos => $i };
      $i += 2;
      next;
    }
    if ($c eq '@') {
      push @tokens, { type => 'BINOP', value => '@', pos => $i++ };
      next;
    }

    # Character literal $x
    if ($c eq '$') {
      _error('Unterminated character literal', $i) if $i + 1 >= $n;
      my $ch = substr($src, $i + 1, 1);
      push @tokens, { type => 'CHAR', value => $ch, pos => $i };
      $i += 2;
      next;
    }

    # String literal '...' ('' escapes ')
    if ($c eq "'") {
      my $start = $i++;
      my $out = '';
      my $closed = 0;
      while ($i < $n) {
        if (substr($src, $i, 1) eq "'") {
          if ($i + 1 < $n && substr($src, $i + 1, 1) eq "'") {
            $out .= "'";
            $i += 2;
            next;
          }
          $i++;
          $closed = 1;
          last;
        }
        $out .= substr($src, $i++, 1);
      }
      _error('Unterminated string literal', $start) if !$closed;
      push @tokens, { type => 'STRING', value => "$out", pos => $start };
      next;
    }

    # Hash: #(...), #[...], #'...', #ident
    if ($c eq '#') {
      my $start = $i++;
      my $next_c = $i < $n ? substr($src, $i, 1) : '';

      if ($next_c eq '(') {
        push @tokens, { type => '#(', value => '#(', pos => $start };
        $i++;
        next;
      }

      if ($next_c eq '[') {
        $i++;
        my @bytes;
        my $closed = 0;
        while ($i < $n) {
          while ($i < $n && _is_ws(substr($src, $i, 1))) { $i++; }
          if ($i < $n && substr($src, $i, 1) eq ']') {
            $i++;
            $closed = 1;
            last;
          }
          my $num_start = $i;
          while ($i < $n && _is_digit(substr($src, $i, 1))) { $i++; }
          _error('Expected byte integer in #[...]', $i) if $i == $num_start;
          my $v = int(substr($src, $num_start, $i - $num_start));
          if ($v < 0 || $v > 255) {
            _error("Byte value $v out of range 0..255", $num_start);
          }
          push @bytes, $v;
        }
        _error('Unterminated ByteArray #[...]', $start) if !$closed;
        push @tokens, { type => 'BYTES', value => StoreString::Bytes->new(\@bytes), pos => $start };
        next;
      }

      if ($next_c eq "'") {
        $i++;
        my $out = '';
        my $closed = 0;
        while ($i < $n) {
          if (substr($src, $i, 1) eq "'") {
            if ($i + 1 < $n && substr($src, $i + 1, 1) eq "'") {
              $out .= "'";
              $i += 2;
              next;
            }
            $i++;
            $closed = 1;
            last;
          }
          $out .= substr($src, $i++, 1);
        }
        _error('Unterminated quoted symbol', $start) if !$closed;
        push @tokens, { type => 'SYMBOL', value => "$out", pos => $start };
        next;
      }

      if ($i < $n && _is_ident_start($next_c)) {
        my $s = $i;
        while ($i < $n && (_is_ident_part(substr($src, $i, 1)) || substr($src, $i, 1) eq ':')) {
          $i++;
        }
        my $sym = substr($src, $s, $i - $s);
        _error("Invalid symbol '#$sym'", $start) if $sym !~ $IDENT_SYMBOL_RE;
        push @tokens, { type => 'SYMBOL', value => $sym, pos => $start };
        next;
      }

      _error('Invalid # literal', $start);
    }

    # Numbers: decimal int, radix int (16rFF), float
    if (_is_digit($c) || ($c eq '-' && $i + 1 < $n && _is_digit(substr($src, $i + 1, 1)))) {
      my $start = $i;
      my $neg = ($c eq '-');
      $i++ if $neg;
      my $d_start = $i;
      while ($i < $n && _is_digit(substr($src, $i, 1))) { $i++; }

      if ($i < $n && substr($src, $i, 1) eq 'r') {
        my $radix = int(substr($src, $d_start, $i - $d_start));
        _error("Invalid radix $radix", $start) if $radix < 2 || $radix > 36;
        $i++;
        my $r_start = $i;
        while ($i < $n && substr($src, $i, 1) =~ /\A[0-9A-Za-z]\z/) { $i++; }
        _error('Missing radix digits', $start) if $i == $r_start;
        my $digits = uc(substr($src, $r_start, $i - $r_start));
        my $val = 0;
        for my $ch (split //, $digits) {
          my $d = ($ch ge '0' && $ch le '9') ? ord($ch) - ord('0')
                : ($ch ge 'A' && $ch le 'Z') ? ord($ch) - ord('A') + 10
                : -1;
          _error("Invalid digit '$ch' for radix $radix", $start) if $d < 0 || $d >= $radix;
          $val = $val * $radix + $d;
        }
        my $signed = $neg ? -$val : $val;
        push @tokens, { type => 'INT', value => int($signed), pos => $start };
        next;
      }

      my $is_float = 0;
      if ($i < $n && substr($src, $i, 1) eq '.' && $i + 1 < $n && _is_digit(substr($src, $i + 1, 1))) {
        $is_float = 1;
        $i++;
        while ($i < $n && _is_digit(substr($src, $i, 1))) { $i++; }
      }
      if ($i < $n && (substr($src, $i, 1) eq 'e' || substr($src, $i, 1) eq 'E')) {
        $is_float = 1;
        $i++;
        if ($i < $n && (substr($src, $i, 1) eq '+' || substr($src, $i, 1) eq '-')) {
          $i++;
        }
        my $e_start = $i;
        while ($i < $n && _is_digit(substr($src, $i, 1))) { $i++; }
        _error('Invalid float exponent', $start) if $i == $e_start;
      }

      my $raw = substr($src, $start, $i - $start);
      if ($is_float) {
        my $fval = unpack('d', pack('d', 0 + $raw));
        push @tokens, { type => 'FLOAT', value => $fval, pos => $start };
      } else {
        my $ival = int($raw);
        push @tokens, { type => 'INT', value => $ival, pos => $start };
      }
      next;
    }

    # Identifiers and keywords
    if (_is_ident_start($c)) {
      my $start = $i;
      while ($i < $n && _is_ident_part(substr($src, $i, 1))) { $i++; }
      if ($i < $n && substr($src, $i, 1) eq ':' && !($i + 1 < $n && substr($src, $i + 1, 1) eq '=')) {
        $i++;
        push @tokens, { type => 'KEYWORD', value => substr($src, $start, $i - $start), pos => $start };
      } else {
        my $word = substr($src, $start, $i - $start);
        _error("Forbidden assignment '_'", $start) if $word eq '_';
        push @tokens, { type => 'IDENT', value => $word, pos => $start };
      }
      next;
    }

    _error("Unexpected character '$c'", $i);
  }

  push @tokens, { type => 'EOF', value => undef, pos => $n };
  return \@tokens;
}

# ---------------------------------------------------------------------------
# Recursive-descent parser & safe evaluator
# ---------------------------------------------------------------------------

{
  package StoreString::_Parser;
  use strict;
  use warnings;
  use Scalar::Util qw(blessed);

  sub new {
    my ($class, $tokens, $max_depth) = @_;
    return bless {
      tokens    => $tokens,
      i         => 0,
      depth     => 0,
      max_depth => defined $max_depth ? $max_depth : 64,
    }, $class;
  }

  sub _peek { $_[0]->{tokens}[ $_[0]->{i} ] }
  sub _next { $_[0]->{tokens}[ $_[0]->{i}++ ] }

  sub _enter {
    my ($self) = @_;
    if (++$self->{depth} > $self->{max_depth}) {
      StoreString::_error("Maximum nesting depth ($self->{max_depth}) exceeded", $self->_peek->{pos});
    }
  }

  sub _leave {
    my ($self) = @_;
    $self->{depth}--;
  }

  sub parse_document {
    my ($self) = @_;
    my $val = $self->_parse_cascade;
    if ($self->_peek->{type} ne 'EOF') {
      my $tok = $self->_peek;
      my $label = defined $tok->{value} ? $tok->{value} : $tok->{type};
      StoreString::_error("Unexpected token '$label'", $tok->{pos});
    }
    if (blessed($val) && $val->isa('StoreString::_ClassRef')) {
      StoreString::_error("Bare class reference '" . $val->name . "' is not a valid value", 0);
    }
    return $val;
  }

  sub _parse_cascade {
    my ($self) = @_;
    my $first  = $self->_parse_keyword_with_receiver;
    my $result = $first->{value};
    return $result if $self->_peek->{type} ne ';';

    if (!$first->{has_message}) {
      StoreString::_error('Cascade requires an initial message send', $self->_peek->{pos});
    }

    my $receiver = $first->{receiver};
    while ($self->_peek->{type} eq ';') {
      $self->_next;
      my $t = $self->_peek->{type};
      if ($t eq 'KEYWORD') {
        my ($selector, $args) = $self->_parse_keyword_msg;
        $result = $self->_send_keyword($receiver, $selector, $args);
      } elsif ($t eq 'BINOP') {
        my $op  = $self->_next;
        my $rhs = $self->_parse_unary;
        $result = $self->_send_binary($receiver, $op->{value}, $rhs, $op->{pos});
      } elsif ($t eq 'IDENT') {
        my $sel = $self->_next;
        $result = $self->_send_unary($receiver, $sel->{value}, $sel->{pos});
      } else {
        StoreString::_error('Expected message after cascade ;', $self->_peek->{pos});
      }
    }
    return $result;
  }

  sub _parse_keyword_with_receiver {
    my ($self) = @_;
    my $bin = $self->_parse_binary_with_receiver;
    if ($self->_peek->{type} eq 'KEYWORD') {
      my $receiver = $bin->{value};
      my ($selector, $args) = $self->_parse_keyword_msg;
      return {
        receiver    => $receiver,
        value       => $self->_send_keyword($receiver, $selector, $args),
        has_message => 1,
      };
    }
    return $bin;
  }

  sub _parse_keyword_msg {
    my ($self) = @_;
    my (@parts, @args);
    while ($self->_peek->{type} eq 'KEYWORD') {
      push @parts, $self->_next->{value};
      push @args,  $self->_parse_binary;
    }
    return (join('', @parts), \@args);
  }

  sub _parse_binary_with_receiver {
    my ($self) = @_;
    my $un = $self->_parse_unary_with_receiver;
    return $un if $self->_peek->{type} ne 'BINOP';

    my $receiver = $un->{value};
    my $value    = $receiver;
    while ($self->_peek->{type} eq 'BINOP') {
      my $op  = $self->_next;
      my $rhs = $self->_parse_unary;
      $receiver = $value;
      $value    = $self->_send_binary($receiver, $op->{value}, $rhs, $op->{pos});
    }
    return { receiver => $receiver, value => $value, has_message => 1 };
  }

  sub _parse_binary {
    my ($self) = @_;
    return $self->_parse_binary_with_receiver->{value};
  }

  sub _parse_unary_with_receiver {
    my ($self) = @_;
    my $receiver    = $self->_parse_primary;
    my $value       = $receiver;
    my $has_message = 0;
    while ($self->_peek->{type} eq 'IDENT') {
      my $sel = $self->_next;
      $receiver    = $value;
      $value       = $self->_send_unary($receiver, $sel->{value}, $sel->{pos});
      $has_message = 1;
    }
    return { receiver => $receiver, value => $value, has_message => $has_message };
  }

  sub _parse_unary {
    my ($self) = @_;
    return $self->_parse_unary_with_receiver->{value};
  }

  sub _parse_primary {
    my ($self) = @_;
    my $tok = $self->_peek;
    my $t   = $tok->{type};

    if ($t eq 'INT' || $t eq 'FLOAT' || $t eq 'STRING' || $t eq 'BYTES') {
      $self->_next;
      return $tok->{value};
    }
    if ($t eq 'CHAR') {
      $self->_next;
      return StoreString::Char->new($tok->{value});
    }
    if ($t eq 'SYMBOL') {
      $self->_next;
      return StoreString::Symbol->new($tok->{value});
    }
    if ($t eq '#(') {
      $self->_next;
      return $self->_parse_literal_array;
    }
    if ($t eq '(') {
      $self->_enter;
      $self->_next;
      my $val = $self->_parse_cascade;
      if ($self->_peek->{type} ne ')') {
        StoreString::_error("Expected ')'", $self->_peek->{pos});
      }
      $self->_next;
      $self->_leave;
      return $val;
    }
    if ($t eq 'IDENT') {
      $self->_next;
      my $w = $tok->{value};
      return undef              if $w eq 'nil';
      return StoreString::TRUE  if $w eq 'true';
      return StoreString::FALSE if $w eq 'false';
      return StoreString::_ClassRef->new($w) if StoreString::_is_upper(substr($w, 0, 1));
      StoreString::_error("Unknown identifier '$w'", $tok->{pos});
    }

    my $label = defined $tok->{value} ? $tok->{value} : $t;
    StoreString::_error("Unexpected token '$label'", $tok->{pos});
  }

  sub _parse_literal_array {
    my ($self) = @_;
    $self->_enter;
    my @items;
    while ($self->_peek->{type} ne ')') {
      my $tok = $self->_peek;
      my $t   = $tok->{type};
      if ($t eq 'EOF') {
        StoreString::_error('Unterminated literal array #(...)', $tok->{pos});
      }
      if ($t eq '(' || $t eq '#(') {
        $self->_next;
        push @items, $self->_parse_literal_array;
      } elsif ($t eq 'IDENT') {
        $self->_next;
        my $w = $tok->{value};
        if ($w eq 'nil') {
          push @items, undef;
        } elsif ($w eq 'true') {
          push @items, StoreString::TRUE;
        } elsif ($w eq 'false') {
          push @items, StoreString::FALSE;
        } else {
          push @items, StoreString::Symbol->new($w);
        }
      } elsif ($t eq 'INT' || $t eq 'FLOAT' || $t eq 'STRING' || $t eq 'BYTES') {
        $self->_next;
        push @items, $tok->{value};
      } elsif ($t eq 'CHAR') {
        $self->_next;
        push @items, StoreString::Char->new($tok->{value});
      } elsif ($t eq 'SYMBOL') {
        $self->_next;
        push @items, StoreString::Symbol->new($tok->{value});
      } else {
        my $label = defined $tok->{value} ? $tok->{value} : $t;
        StoreString::_error("Unexpected token '$label' inside literal array", $tok->{pos});
      }
    }
    $self->_next;
    $self->_leave;
    return \@items;
  }

  sub _send_unary {
    my ($self, $receiver, $selector, $pos) = @_;
    return $receiver if $selector eq 'yourself';
    if (blessed($receiver) && $receiver->isa('StoreString::_ClassRef') && $selector eq 'new') {
      my $name = $receiver->name;
      return StoreString::Dict->new if $name eq 'Dictionary' || $name eq 'IdentityDictionary';
      return []                     if $name eq 'OrderedCollection' || $name eq 'Array';
      return StoreString::Set->new  if $name eq 'Set';
      return StoreString::Record->new($name, {}, []);
    }
    StoreString::_error("Disallowed unary message '$selector'", $pos);
  }

  sub _send_binary {
    my ($self, $receiver, $op, $rhs, $pos) = @_;
    return StoreString::Association->new($receiver, $rhs) if $op eq '->';
    return StoreString::Point->new($receiver, $rhs)       if $op eq '@';
    StoreString::_error("Disallowed binary operator '$op'", $pos);
  }

  sub _send_keyword {
    my ($self, $receiver, $selector, $args) = @_;

    if (blessed($receiver) && $receiver->isa('StoreString::_ClassRef')) {
      my $name = $receiver->name;
      if ($name eq 'OrderedCollection' || $name eq 'Array') {
        return [ @$args ] if $selector =~ $WITH_SELECTOR_RE;
        StoreString::_error("Disallowed class message '$selector' on $name");
      }
      if ($name eq 'Set') {
        return StoreString::Set->new(@$args) if $selector =~ $WITH_SELECTOR_RE;
        StoreString::_error("Disallowed class message '$selector' on $name");
      }
      if ($name eq 'Dictionary' || $name eq 'IdentityDictionary') {
        StoreString::_error("Disallowed class message '$selector' on $name");
      }
      my @keys = split /:/, $selector;
      my $record = StoreString::Record->new($name, {}, []);
      for (my $k = 0; $k < @keys; $k++) {
        $record->set_field($keys[$k], $args->[$k]);
      }
      return $record;
    }

    if (blessed($receiver) && $receiver->isa('StoreString::Dict') && $selector eq 'at:put:') {
      return $receiver->set($args->[0], $args->[1]);
    }

    if (ref($receiver) eq 'ARRAY') {
      if ($selector eq 'add:') {
        push @$receiver, $args->[0];
        return $args->[0];
      }
      if ($selector eq 'addAll:' && ref($args->[0]) eq 'ARRAY') {
        push @$receiver, @{ $args->[0] };
        return $args->[0];
      }
    }

    if (blessed($receiver) && $receiver->isa('StoreString::Set')) {
      if ($selector eq 'add:') {
        return $receiver->add($args->[0]);
      }
      if ($selector eq 'addAll:') {
        if (ref($args->[0]) eq 'ARRAY') {
          $receiver->add($_) for @{ $args->[0] };
          return $args->[0];
        }
        if (blessed($args->[0]) && $args->[0]->isa('StoreString::Set')) {
          $receiver->add($_) for @{ $args->[0]->items };
          return $args->[0];
        }
      }
    }

    if (blessed($receiver) && $receiver->isa('StoreString::Record')) {
      my @keys = split /:/, $selector;
      if (@keys == 1) {
        return $receiver->set_field($keys[0], $args->[0]);
      }
    }

    StoreString::_error("Disallowed keyword message '$selector'");
  }
}

# ---------------------------------------------------------------------------
# Public API: parse, stringify, parse_chunks, stringify_chunks
# ---------------------------------------------------------------------------

sub parse {
  my ($input, %opts) = @_;
  my $max_depth = exists $opts{max_depth} ? $opts{max_depth} : 64;
  my $tokens = _tokenize($input);
  return StoreString::_Parser->new($tokens, $max_depth)->parse_document;
}

sub _escape_single_quoted {
  my ($s) = @_;
  $s =~ s/'/''/g;
  return "'$s'";
}

sub _is_pure_literal {
  my ($v) = @_;
  return 1 if !defined $v;
  if (!ref $v) {
    return 1;
  }
  if (blessed($v)) {
    return 1 if $v->isa('StoreString::Bool')
             || $v->isa('StoreString::Symbol')
             || $v->isa('StoreString::Char')
             || $v->isa('StoreString::Bytes');
    return 0;
  }
  if (ref($v) eq 'ARRAY') {
    for my $el (@$v) {
      return 0 if !_is_pure_literal($el);
    }
    return 1;
  }
  return 0;
}

sub _stringify_literal_element {
  my ($v) = @_;
  if (ref($v) eq 'ARRAY') {
    return '(' . join(' ', map { _stringify_literal_element($_) } @$v) . ')';
  }
  return stringify($v);
}

sub stringify {
  my ($v) = @_;
  return 'nil' if !defined $v;

  if (!ref $v) {
    my $kind = _scalar_kind($v);
    if ($kind eq 'int') {
      return sprintf('%d', $v);
    }
    if ($kind eq 'float') {
      _error('Non-finite numbers are not supported') if !_is_finite($v);
      my $s = "$v";
      $s .= '.0' if $s !~ /[.eE]/;
      return $s;
    }
    return _escape_single_quoted($v);
  }

  if (blessed($v)) {
    return $v ? 'true' : 'false' if $v->isa('StoreString::Bool');
    return '$' . $v->char        if $v->isa('StoreString::Char');
    if ($v->isa('StoreString::Symbol')) {
      my $name = $v->name;
      return $name =~ $IDENT_SYMBOL_RE
        ? "#$name"
        : '#' . _escape_single_quoted($name);
    }
    if ($v->isa('StoreString::Bytes')) {
      return '#[' . join(' ', @{ $v->bytes }) . ']';
    }
    if ($v->isa('StoreString::Association')) {
      return '(' . stringify($v->key) . ' -> ' . stringify($v->value) . ')';
    }
    if ($v->isa('StoreString::Point')) {
      return '(' . stringify($v->x) . ' @ ' . stringify($v->y) . ')';
    }
    if ($v->isa('StoreString::Set')) {
      my $items = $v->items;
      return '(Set new)' if !@$items;
      return '(Set new ' . join('; ', map { 'add: ' . stringify($_) } @$items) . '; yourself)';
    }
    if ($v->isa('StoreString::Dict')) {
      my $entries = $v->entries;
      return '(Dictionary new)' if !@$entries;
      my @parts = map { 'at: ' . stringify($_->[0]) . ' put: ' . stringify($_->[1]) } @$entries;
      return '(Dictionary new ' . join('; ', @parts) . '; yourself)';
    }
    if ($v->isa('StoreString::Record')) {
      my $order = $v->field_order;
      return '(' . $v->class_name . ' new)' if !@$order;
      my $fields = $v->fields;
      my @parts = map { "$_: " . stringify($fields->{$_}) } @$order;
      return '(' . $v->class_name . ' ' . join(' ', @parts) . ')';
    }
    _error('Unsupported object type: ' . ref($v));
  }

  if (ref($v) eq 'ARRAY') {
    return '#()' if !@$v;
    if (_is_pure_literal($v)) {
      return '#(' . join(' ', map { _stringify_literal_element($_) } @$v) . ')';
    }
    return '(OrderedCollection new ' . join('; ', map { 'add: ' . stringify($_) } @$v) . '; yourself)';
  }

  if (ref($v) eq 'HASH') {
    my @keys = sort keys %$v;
    return '(Dictionary new)' if !@keys;
    my @parts = map { 'at: ' . _escape_single_quoted($_) . ' put: ' . stringify($v->{$_}) } @keys;
    return '(Dictionary new ' . join('; ', @parts) . '; yourself)';
  }

  _error('Unsupported value type: ' . ref($v));
}

sub parse_chunks {
  my ($input, %opts) = @_;
  _error('Input must be a defined string', 0) if !defined $input;

  my @frames;
  my $i = 0;
  my $n = length($input);
  my $pending_header;

  my $read_chunk_body = sub {
    my $out = '';
    while ($i < $n) {
      if (substr($input, $i, 1) eq '!') {
        if ($i + 1 < $n && substr($input, $i + 1, 1) eq '!') {
          $out .= '!';
          $i += 2;
          next;
        }
        $i++;
        return $out;
      }
      $out .= substr($input, $i++, 1);
    }
    _error('Truncated chunk: missing terminating !', $i);
  };

  while ($i < $n) {
    while ($i < $n && _is_ws(substr($input, $i, 1))) { $i++; }
    last if $i >= $n;

    if (substr($input, $i, 1) eq '!') {
      $i++;
      # An empty terminator chunk (like "! !" at the end of a Smalltalk fileout section)
      # has only whitespace or EOF following the bang.
      my $j = $i;
      while ($j < $n && _is_ws(substr($input, $j, 1))) { $j++; }
      last if $j >= $n;

      my $header_body = $read_chunk_body->();
      $header_body =~ s/\A\s+//;
      $header_body =~ s/\s+\z//;
      next if length($header_body) == 0;

      $pending_header = parse($header_body, %opts);
      next;
    }

    my $body = $read_chunk_body->();
    $body =~ s/\A\s+//;
    $body =~ s/\s+\z//;
    next if length($body) == 0;

    push @frames, StoreString::Chunk->new(parse($body, %opts), $pending_header);
    $pending_header = undef;
  }

  if (defined $pending_header) {
    _error('Dangling header chunk without payload', $i);
  }

  return \@frames;
}

sub _escape_chunk {
  my ($s) = @_;
  $s =~ s/!/!!/g;
  return $s;
}

sub stringify_chunks {
  my ($chunks) = @_;
  my $out = '';
  for my $chunk (@$chunks) {
    if (defined $chunk->header) {
      $out .= '!' . _escape_chunk(stringify($chunk->header)) . "!\n";
    }
    $out .= _escape_chunk(stringify($chunk->value)) . "!\n";
  }
  return $out;
}

1;
