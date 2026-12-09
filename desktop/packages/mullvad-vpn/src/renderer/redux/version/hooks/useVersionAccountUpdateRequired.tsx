import { useSelector } from '../../store';

export const useVersionAccountUpdateRequired = () => {
  return {
    accountUpdateRequired: useSelector((state) => state.version.accountUpdateRequired),
  };
};
