import styled from 'styled-components';

export const StyledRemoveButton = styled.button<{ $disabled: boolean }>(({ $disabled }) => ({
  background: 'transparent',
  border: 'none',
  color: $disabled ? 'rgba(255,255,255,0.3)' : 'rgba(255,255,255,0.7)',
  cursor: $disabled ? 'not-allowed' : 'pointer',
  fontSize: '18px',
  lineHeight: 1,
  padding: '0 4px',
  '&:hover': {
    color: $disabled ? 'rgba(255,255,255,0.3)' : 'white',
  },
}));

export const StyledAddButton = styled.button<{ $disabled: boolean }>(({ $disabled }) => ({
  background: 'transparent',
  border: 'none',
  color: $disabled ? 'rgba(255,255,255,0.3)' : '#44ad4d',
  cursor: $disabled ? 'not-allowed' : 'pointer',
  fontFamily: 'inherit',
  fontSize: '14px',
  padding: '4px 0',
  textAlign: 'start',
  '&:hover': {
    textDecoration: $disabled ? 'none' : 'underline',
  },
}));
